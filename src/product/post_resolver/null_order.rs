use super::*;

#[derive(Clone, Copy)]
pub(super) enum NullOrderOffence {
    NullsLastAscending,
    NullsFirstDescending,
}

impl NullOrderOffence {
    pub(super) fn rejection(self, site: &str) -> String {
        let (spelling, direction) = match self {
            NullOrderOffence::NullsLastAscending => ("NULLS LAST", "ascending"),
            NullOrderOffence::NullsFirstDescending => ("NULLS FIRST", "descending"),
        };
        format!("{spelling} not supported with {direction} sort order in {site}.")
    }
}

pub(super) const AGGREGATE_SITE: &str = "aggregate functions";
pub(super) const ANALYTIC_RANGE_SITE: &str = "RANGE clauses of analytic functions";

pub(super) fn first_offending_key(items: &[r::OrderByItem]) -> Option<NullOrderOffence> {
    items
        .iter()
        .find_map(|item| match (item.is_descending, item.null_order) {
            (false, r::NullOrderMode::NullsLast) => Some(NullOrderOffence::NullsLastAscending),
            (true, r::NullOrderMode::NullsFirst) => Some(NullOrderOffence::NullsFirstDescending),
            (false, r::NullOrderMode::NullsFirst | r::NullOrderMode::Unspecified)
            | (true, r::NullOrderMode::NullsLast | r::NullOrderMode::Unspecified) => None,
        })
}
