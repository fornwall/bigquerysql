use super::*;
use crate::product::privacy_option::{
    a_value_bigquery_refuses, an_unset_option, reads_a_privacy_policy,
};

pub(super) fn aggregation_threshold_error(
    scan: &r::AggregationThresholdAggregateScan,
    reads_a_policy: bool,
) -> Option<String> {
    for refused in ["max_groups_contributed", "max_rows_contributed"] {
        if names_it(&scan.option_list, refused) {
            return Some(crate::product::privacy_option::an_unsupported_option(
                "AGGREGATION_THRESHOLD",
                refused,
            ));
        }
    }
    let has = |name: &str| names_it(&scan.option_list, name);
    (!(has("threshold") && has("privacy_unit_column")) && !reads_a_policy).then(|| {
        "SELECT WITH AGGREGATION_THRESHOLD must query at least one table with privacy policy or \
         specify threshold and privacy_unit_column options."
            .to_string()
    })
}

pub(super) fn a_missing_privacy_unit_column(
    scan: &r::DifferentialPrivacyAggregateScan,
    reads_a_policy: bool,
) -> Option<Error> {
    (!names_it(&scan.option_list, "privacy_unit_column") && !reads_a_policy).then(|| {
        Error::product_restriction(
            Some(crate::error::Span::new(0, 0)),
            "A SELECT WITH DIFFERENTIAL_PRIVACY query must query data with a specified privacy \
             unit column",
        )
    })
}

pub(super) fn a_differential_privacy_value_bigquery_refuses(
    scan: &r::DifferentialPrivacyAggregateScan,
    reads_a_policy: bool,
) -> Option<Error> {
    let refusal = scan
        .option_list
        .iter()
        .find_map(a_value_bigquery_refuses)
        .or_else(|| {
            if reads_a_policy {
                return None;
            }
            ["EPSILON", "DELTA"]
                .into_iter()
                .find(|name| !names_it(&scan.option_list, name))
                .map(an_unset_option)
        })?;
    Some(Error::product_restriction(None, refusal))
}

pub(super) fn an_aggregation_threshold_value_that_is_not_a_literal(
    scan: &r::AggregationThresholdAggregateScan,
) -> Option<Error> {
    scan.option_list
        .iter()
        .any(|option| {
            option.name.eq_ignore_ascii_case("threshold")
                && !matches!(option.value, r::Expr::Literal { .. })
        })
        .then(|| {
            Error::product_restriction(
                None,
                "Aggregation threshold option must be an INT64 literal.",
            )
        })
}

pub(super) fn privacy_policy_entries<'a>(
    nodes: impl Iterator<Item = r::visit::Node<'a>>,
) -> Vec<&'a str> {
    let mut entries = Vec::new();
    for node in nodes {
        if let r::visit::Node::WithEntry(entry) = node
            && reads_a_privacy_policy(&entry.subquery, &entries)
        {
            entries.push(entry.name.as_str());
        }
    }
    entries
}
