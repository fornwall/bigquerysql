use super::{Validator, ViolationKind};
use crate::Type;
use crate::analyzer::functions::matches_fixed_signature;
use crate::function::{ArgumentCardinality, Function, FunctionKind};
use crate::resolved::{CallSignature, CallSignatureRepr, Expr, SignatureArgument};

fn supports_windows(function: &Function) -> bool {
    match function {
        Function::Builtin(builtin) => builtin.window().is_some(),
        Function::UserDefined(function) => {
            let options = function.catalog_function_options();
            options.is_some_and(|options| options.window.is_some())
        }
    }
}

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
        let kind = function.kind();
        let fits = match expected_kind {
            FunctionKind::Scalar | FunctionKind::Aggregate => kind == expected_kind,
            FunctionKind::Analytic => kind != FunctionKind::Scalar && supports_windows(function),
        };
        let matches_a_signature = match function {
            Function::Builtin(builtin) => matches_fixed_signature(*builtin, args, result),
            Function::UserDefined(_) => None,
        };
        report! { self, node,
            TypeMismatch if !fits => "{function} has incompatible kind {kind:?}";
            TypeMismatch if matches_a_signature == Some(false) =>
                "{function} argument and result types match no fixed registry signature";
        }
        if let CallSignatureRepr::Concrete(arguments) = signature.repr() {
            self.check_call_signature(node, arguments, args);
        }
    }

    fn check_call_signature(
        &mut self,
        node: &'static str,
        arguments: &[SignatureArgument],
        args: &[Expr],
    ) {
        report! { self, node,
            LengthMismatch if arguments.is_empty() =>
                "a Concrete signature is empty, which EachArgumentRequired already says";
        }
        for (index, argument) in arguments.iter().enumerate() {
            let (cardinality, occurrences) = (argument.cardinality, argument.occurrences);
            let valid = match cardinality {
                ArgumentCardinality::Required => occurrences == 1,
                ArgumentCardinality::Optional => occurrences <= 1,
                ArgumentCardinality::Repeated => true,
            };
            report! { self, node,
                LengthMismatch if !valid =>
                    "signature argument {index} has invalid {cardinality:?} occurrence count \
                     {occurrences}";
                TypeMismatch if occurrences > 0 && argument.ty.is_none() =>
                    "signature argument {index} occurs without a concrete type";
            }
        }
        let mut occurrences = arguments.iter().map(|argument| argument.occurrences);
        let total = occurrences.try_fold(0, usize::checked_add);
        if total != Some(args.len()) {
            report! { self, node,
                LengthMismatch =>
                    "signature occurrence counts do not match the argument count";
            }
            return;
        }
        // Consecutive repeated arguments take turns: a, b, a, b.
        let is_repeated =
            |argument: &SignatureArgument| argument.cardinality == ArgumentCardinality::Repeated;
        let mut position = 0;
        for group in arguments.chunk_by(|a, b| is_repeated(a) && is_repeated(b)) {
            let occurrences = group[0].occurrences;
            if group
                .iter()
                .all(|argument| argument.occurrences == occurrences)
            {
                let turns = (0..occurrences).flat_map(|_| group);
                for (at, argument) in (position..).zip(turns) {
                    if let Some(ty) = &argument.ty {
                        self.check_expr_type(node, &format!("argument {at}"), &args[at], ty);
                    }
                }
            }
            position += group
                .iter()
                .map(|argument| argument.occurrences)
                .sum::<usize>();
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::Type;
    use crate::function::{ArgumentCardinality, BuiltinFunction, Function};
    use crate::resolved::validate::ViolationKind;
    use crate::resolved::validate::test_support::*;
    use crate::resolved::visit::NodeMut;
    use crate::resolved::{CallSignature, Expr, SignatureArgument};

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
