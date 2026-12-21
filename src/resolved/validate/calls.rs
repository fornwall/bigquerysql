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
