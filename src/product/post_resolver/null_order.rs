use super::*;

/// The rejection of the first ORDER BY key whose null order BigQuery does not support in
/// `site`: NULLS LAST ascending or NULLS FIRST descending.
pub(super) fn unsupported_null_order(items: &[r::OrderByItem], site: &str) -> Option<String> {
    items.iter().find_map(|item| {
        let (spelling, direction) = match (item.is_descending, item.null_order) {
            (false, r::NullOrderMode::NullsLast) => ("NULLS LAST", "ascending"),
            (true, r::NullOrderMode::NullsFirst) => ("NULLS FIRST", "descending"),
            (false, r::NullOrderMode::NullsFirst | r::NullOrderMode::Unspecified)
            | (true, r::NullOrderMode::NullsLast | r::NullOrderMode::Unspecified) => return None,
        };
        Some(format!(
            "{spelling} not supported with {direction} sort order in {site}."
        ))
    })
}
