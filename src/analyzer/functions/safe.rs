use crate::BuiltinFunction;
use crate::error::{Error, Span};
use crate::function::SafeErrorMode;

pub(in crate::analyzer) fn resolver_refuses_safe_error_mode(function: BuiltinFunction) -> bool {
    match function.safe_error_mode() {
        SafeErrorMode::ResolverRefuses => true,
        SafeErrorMode::BigQueryAllows
        | SafeErrorMode::BigQueryRefuses
        | SafeErrorMode::Unreachable => false,
    }
}

pub(in crate::analyzer) fn safe_error_mode_not_supported(name: &str, span: Span) -> Error {
    Error::feature_not_enabled(
        Some(span),
        format!(
            "Function {} does not support SAFE error mode",
            crate::lexer::keyword::to_identifier_literal(name)
        ),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_unreachable_verdict_is_exactly_an_entry_no_written_call_resolves() {
        for function in BuiltinFunction::ALL.iter().copied() {
            let resolves_a_written_call =
                !function.is_internal() && (function.is_resolvable() || function.is_graph_scalar());
            let unreachable = matches!(function.safe_error_mode(), SafeErrorMode::Unreachable);
            assert_eq!(
                resolves_a_written_call,
                !unreachable,
                "`{}`: the three other words are measured verdicts about `SAFE.{}(...)`, and \
                 `Unreachable` is the absence of one — admissible only where no written call \
                 reaches the gate. Both directions bind: an entry with `signatures:` left \
                 `Unreachable` resolves calls nobody asked the service about, and a resolvable \
                 name marked `Unreachable` hides the same gap",
                function.name(),
                function.name(),
            );
        }
    }
}
