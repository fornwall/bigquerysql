use super::{Validator, ViolationKind};
use crate::analyzer::functions::matches_fixed_signature;
use crate::function::{ArgumentCardinality, FunctionKind};
use crate::resolved::{CallSignature, CallSignatureRepr, Expr};
use crate::{Function, Type};

impl Validator<'_> {
    pub(super) fn check_call(
        &mut self,
        node: &'static str,
        expected_kind: FunctionKind,
        function: &Function,
        args: &[Expr],
        result: &Type,
        signature: &CallSignature,
    ) {
        let kind_matches = match expected_kind {
            FunctionKind::Scalar | FunctionKind::Aggregate => function.kind() == expected_kind,
            FunctionKind::Analytic => {
                function.kind() != FunctionKind::Scalar
                    && match function {
                        Function::Builtin(builtin) => builtin.window().is_some(),
                        Function::UserDefined(function) => function
                            .catalog_function_options()
                            .is_some_and(|options| options.window.is_some()),
                    }
            }
        };
        self.report_if(!kind_matches, ViolationKind::TypeMismatch, node, || {
            format!("{function} has incompatible kind {:?}", function.kind())
        });
        if let Function::Builtin(builtin) = function {
            self.report_if(
                matches_fixed_signature(*builtin, args, result) == Some(false),
                ViolationKind::TypeMismatch,
                node,
                || {
                    format!(
                        "{function} argument and result types match no fixed registry signature"
                    )
                },
            );
        }
        self.check_call_signature(node, signature, args);
    }

    fn check_call_signature(
        &mut self,
        node: &'static str,
        signature: &CallSignature,
        args: &[Expr],
    ) {
        let CallSignatureRepr::Concrete(arguments) = signature.repr() else {
            return;
        };
        self.report_if(
            arguments.is_empty(),
            ViolationKind::LengthMismatch,
            node,
            || {
                "an empty Concrete signature says the same thing as EachArgumentRequired, so \
             one meaning would have two representations; CallSignature::of collapses it"
            },
        );
        for (index, argument) in arguments.iter().enumerate() {
            let valid = match argument.cardinality {
                ArgumentCardinality::Required => argument.occurrences == 1,
                ArgumentCardinality::Optional => argument.occurrences <= 1,
                ArgumentCardinality::Repeated => true,
            };
            self.report_if(!valid, ViolationKind::LengthMismatch, node, || {
                format!(
                    "signature argument {index} has invalid {:?} occurrence count {}",
                    argument.cardinality, argument.occurrences
                )
            });
            self.report_if(
                argument.occurrences > 0 && argument.ty.is_none(),
                ViolationKind::TypeMismatch,
                node,
                || format!("signature argument {index} occurs without a concrete type"),
            );
        }
        let total = arguments
            .iter()
            .try_fold(0usize, |sum, arg| sum.checked_add(arg.occurrences));
        if total != Some(args.len()) {
            self.report(
                ViolationKind::LengthMismatch,
                node,
                "signature occurrence counts do not match the argument count",
            );
            return;
        }
        let mut remaining = arguments.as_ref();
        let mut offset = 0;
        while let Some(first) = remaining.first() {
            let width = if first.cardinality == ArgumentCardinality::Repeated {
                remaining
                    .iter()
                    .take_while(|arg| arg.cardinality == ArgumentCardinality::Repeated)
                    .count()
            } else {
                1
            };
            let (group, rest) = remaining.split_at(width);
            if group.iter().all(|arg| arg.occurrences == first.occurrences) {
                for occurrence in 0..first.occurrences {
                    for (index, argument) in group.iter().enumerate() {
                        let at = offset + occurrence * width + index;
                        if let Some(ty) = &argument.ty {
                            self.check_expr_type(node, &format!("argument {at}"), &args[at], ty);
                        }
                    }
                }
            }
            offset += group.iter().map(|arg| arg.occurrences).sum::<usize>();
            remaining = rest;
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::function::ArgumentCardinality;
    use crate::resolved::validate::ViolationKind;
    use crate::resolved::validate::test_support::*;
    use crate::resolved::visit::NodeMut;
    use crate::resolved::{CallSignature, Expr, SignatureArgument};
    use crate::{BuiltinFunction, Function, Type};

    #[test]
    fn builtin_calls_preserve_fixed_argument_and_result_types() {
        for (sql, replacement) in [
            ("SELECT ABS(1)", BuiltinFunction::Length),
            ("SELECT TO_HEX(b'x')", BuiltinFunction::ByteLength),
        ] {
            let stmt = perturbed!(sql,
                NodeMut::Expr(Expr::FunctionCall { function, .. }) => {
                    *function = Function::Builtin(replacement);
                }
            );
            assert_eq!(kinds(&stmt), [ViolationKind::TypeMismatch], "{sql}");
        }
        let stmt = perturbed!("SELECT ABS(1)",
            NodeMut::Expr(Expr::FunctionCall { args, .. }) => args.clear());
        assert!(kinds(&stmt).contains(&ViolationKind::TypeMismatch));
    }

    #[test]
    fn call_nodes_preserve_scalar_aggregate_and_analytic_function_kinds() {
        for replacement in [BuiltinFunction::Count, BuiltinFunction::RowNumber] {
            let stmt = perturbed!("SELECT ABS(1)",
                NodeMut::Expr(Expr::FunctionCall { function, .. }) => {
                    *function = Function::Builtin(replacement);
                }
            );
            assert!(kinds(&stmt).contains(&ViolationKind::TypeMismatch));
        }
        let stmt = perturbed!("SELECT SUM(x) FROM t",
            NodeMut::Expr(Expr::AggregateFunctionCall(call)) => {
                call.function = Function::Builtin(BuiltinFunction::Abs);
            }
        );
        assert_eq!(kinds(&stmt), [ViolationKind::TypeMismatch]);
        let stmt = perturbed!("SELECT SUM(x) OVER() FROM t",
            NodeMut::Expr(Expr::AnalyticFunctionCall(call)) => {
                call.function = Function::Builtin(BuiltinFunction::Abs);
            }
        );
        assert_eq!(kinds(&stmt), [ViolationKind::TypeMismatch]);
    }

    #[test]
    fn concrete_call_signatures_preserve_cardinality_and_bound_types() {
        let mut required_without_type = SignatureArgument::any_type(ArgumentCardinality::Required);
        required_without_type.occurrences = 1;
        for (arguments, expected) in [
            (
                vec![SignatureArgument::required(Type::String)],
                ViolationKind::TypeMismatch,
            ),
            (vec![required_without_type], ViolationKind::TypeMismatch),
            (
                vec![SignatureArgument::typed(
                    Type::Int64,
                    ArgumentCardinality::Required,
                    0,
                )],
                ViolationKind::LengthMismatch,
            ),
            (
                vec![SignatureArgument::optional(Type::Int64, 2)],
                ViolationKind::LengthMismatch,
            ),
            (
                vec![SignatureArgument::repeated(Type::Int64, 0)],
                ViolationKind::LengthMismatch,
            ),
            (
                vec![
                    SignatureArgument::repeated(Type::Int64, usize::MAX),
                    SignatureArgument::repeated(Type::Int64, 1),
                ],
                ViolationKind::LengthMismatch,
            ),
        ] {
            let stmt = perturbed!("SELECT ABS(1)",
                NodeMut::Expr(Expr::FunctionCall { signature, args, .. }) => {
                    *signature = CallSignature::of(arguments.clone(), args);
                }
            );
            assert!(kinds(&stmt).contains(&expected), "{arguments:?}");
        }
        let stmt = perturbed!("SELECT CASE WHEN TRUE THEN 1 WHEN FALSE THEN 2 ELSE 3 END",
            NodeMut::Expr(Expr::FunctionCall { signature, args, .. }) => {
                *signature = CallSignature::of(vec![
                    SignatureArgument::repeated(Type::String, 2),
                    SignatureArgument::repeated(Type::Int64, 2),
                    SignatureArgument::required(Type::Int64),
                ], args);
            }
        );
        assert_eq!(kinds(&stmt), [ViolationKind::TypeMismatch; 2]);
    }

    #[test]
    fn call_validation_accepts_generic_optional_and_interleaved_signatures() {
        for sql in [
            "SELECT COALESCE(1, 2, 3)",
            "SELECT CASE WHEN TRUE THEN 1 WHEN FALSE THEN 2 ELSE 3 END",
            "SELECT CASE 1 WHEN 1 THEN 'one' WHEN 2 THEN 'two' ELSE 'other' END",
            "SELECT JSON_OBJECT('a', 1, 'b', 'text')",
            "SELECT FORMAT('%d %s', 1, 'text')",
            "SELECT JSON_STRIP_NULLS(JSON '{\"a\":null}', include_arrays => FALSE)",
            "SELECT REGEXP_REPLACE('hello', 'l', 'x')",
            "SELECT ROUND(1.2, 1)",
            "SELECT ARRAY_IS_DISTINCT(ERROR('x'))",
            "SELECT SUM(x), COUNT(*) FROM t",
            "SELECT SUM(x) OVER(), ROW_NUMBER() OVER() FROM t",
        ] {
            analyzed(sql);
        }
    }
}
