use super::{analyzed, builtin_call, catalog, literal_values};
use bigquerysql::resolved::BuiltinFunction;
use bigquerysql::{analyze, resolved as r};

#[test]
fn named_arguments_bind_and_materialize_their_defaults() {
    let statement = analyzed("SELECT CONTAINS_SUBSTR('abc', 'b')");
    let (args, _) = builtin_call(&statement, BuiltinFunction::ContainsSubstr);
    assert_eq!(
        literal_values(&args[2..]),
        [r::Value::String("JSON_VALUES".into())]
    );
}

#[test]
fn no_registered_builtin_name_is_reported_as_not_found() {
    let not_found: Vec<String> = BuiltinFunction::ALL
        .iter()
        .filter(|builtin| !builtin.name().starts_with('$'))
        .map(|builtin| format!("SELECT {}()", builtin.name()))
        .filter_map(|sql| analyze(&sql, &catalog()).err())
        .map(|error| error.to_string())
        .filter(|rendered| rendered.starts_with("Function not found"))
        .collect();
    assert_eq!(not_found, Vec::<String>::new());
}

#[test]
fn registered_argument_names_reach_the_resolved_signature() {
    let names = |sql: &str, builtin| {
        let statement = analyzed(sql);
        let (_, signature) = builtin_call(&statement, builtin);
        signature
            .iter()
            .map(|argument| argument.name().map(str::to_owned))
            .collect::<Vec<_>>()
    };
    let named = |names: &[&str]| {
        names
            .iter()
            .map(|name| Some(name.to_string()))
            .collect::<Vec<_>>()
    };
    // Only JSON_KEYS's third slot has a name.
    assert_eq!(
        names(
            "SELECT JSON_KEYS(JSON '{}', 1, mode => 'lax')",
            BuiltinFunction::JsonKeys
        ),
        [None, None, Some("mode".to_owned())]
    );
    // A name belongs to the slot, whether the call wrote it or left it to its default.
    assert_eq!(
        names(
            "SELECT MAKE_INTERVAL(1, day => 3)",
            BuiltinFunction::MakeInterval
        ),
        named(&["year", "month", "day", "hour", "minute", "second"])
    );
    // All-required named slots cannot use the nameless each-argument-required shorthand.
    assert_eq!(
        names(
            "SELECT ARRAY_SLICE([1, 2], 0, -1)",
            BuiltinFunction::ArraySlice
        ),
        named(&["array_to_slice", "start_offset", "end_offset"])
    );
    assert_eq!(
        names(
            "SELECT REGEXP_EXTRACT('abc', 'b')",
            BuiltinFunction::RegexpExtract
        ),
        [None, None, None, None]
    );
    assert_eq!(
        names(
            "SELECT STARTS_WITH('abc', 'a')",
            BuiltinFunction::StartsWith
        ),
        [None, None]
    );
}
