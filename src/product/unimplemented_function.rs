use crate::error::Error;
use crate::function::BuiltinFunction;

pub(crate) fn rejected_at_the_function_name(builtin: BuiltinFunction) -> Option<Error> {
    matches!(
        builtin,
        BuiltinFunction::TimestampFromUnixMicros
            | BuiltinFunction::TimestampFromUnixMillis
            | BuiltinFunction::TimestampFromUnixSeconds
    )
    .then(|| {
        Error::product_restriction(
            None,
            format!(
                "Function {} is not yet implemented",
                builtin.name().to_ascii_uppercase()
            ),
        )
    })
}
