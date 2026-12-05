use crate::BuiltinFunction;

pub(in crate::analyzer) fn is_bigquery_routine(name: &str) -> bool {
    BuiltinFunction::lookup_by_name_or_alias(name).is_some() || is_table_valued_routine(name)
}

pub(in crate::analyzer) fn is_table_valued_routine(name: &str) -> bool {
    crate::resolved::BuiltinTableValuedFunction::lookup(name).is_some()
        || name.eq_ignore_ascii_case("graph_expand")
}

pub(super) fn function_suggestion_names() -> impl Iterator<Item = &'static str> {
    BuiltinFunction::ALL
        .iter()
        .filter(|func| func.is_suggestible())
        .map(|func| func.name())
}
