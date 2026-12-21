use super::*;
use crate::bigquery::privacy_option::{option_value_error, reads_privacy_policy, unset_option};

/// The rejections of differential privacy and aggregation threshold queries, which BigQuery
/// reports before any query rule, whichever query block they are in.
pub(super) fn privacy_restrictions(
    stmt: &r::Statement,
    checking: Checking,
    deferred: &mut DeferredErrors,
) -> Result<()> {
    if checking == Checking::ForeignKeyWithoutPrimaryKey {
        return deferred.report(ErrorPriority::DifferentialPrivacyFunction);
    }
    let follows_calls = !checking.defers_body();
    let mut aggregation_threshold = None;
    let mut threshold_literal = None;
    let mut privacy_unit = None;
    let mut differential_privacy_value = None;
    let mut policy_entries = None;
    let mut reads_a_policy = |input: &r::Scan| {
        let entries = policy_entries.get_or_insert_with(|| {
            privacy_policy_entries(
                nodes_through_called_bodies(stmt, follows_calls).map(|(node, _)| node),
            )
        });
        reads_privacy_policy(input, entries)
    };
    for (node, called_body) in nodes_through_called_bodies(stmt, follows_calls) {
        match node.as_scan() {
            Some(r::Scan::AggregationThresholdAggregate(scan))
                if !called_body && aggregation_threshold.is_none() =>
            {
                aggregation_threshold =
                    aggregation_threshold_error(scan, reads_a_policy(&scan.input));
                threshold_literal = threshold_literal.or_else(|| non_literal_threshold_value(scan));
            }
            Some(r::Scan::DifferentialPrivacyAggregate(scan)) => {
                let reads_a_policy = reads_a_policy(&scan.input);
                if !called_body {
                    privacy_unit =
                        privacy_unit.or_else(|| missing_privacy_unit_column(scan, reads_a_policy));
                }
                if follows_calls {
                    differential_privacy_value = differential_privacy_value
                        .or_else(|| rejected_differential_privacy_value(scan, reads_a_policy));
                }
            }
            _ => {}
        }
    }
    if let Some(error) = privacy_unit.or(threshold_literal) {
        return Err(error);
    }
    deferred.report(ErrorPriority::DifferentialPrivacyFunction)?;
    if let Some(error) = differential_privacy_value {
        return Err(error);
    }
    aggregation_threshold.map_or(Ok(()), reject)
}

fn aggregation_threshold_error(
    scan: &r::AggregationThresholdAggregateScan,
    reads_a_policy: bool,
) -> Option<String> {
    for rejected in ["max_groups_contributed", "max_rows_contributed"] {
        if has_option(&scan.option_list, rejected) {
            return Some(crate::bigquery::privacy_option::unsupported_option(
                "AGGREGATION_THRESHOLD",
                rejected,
            ));
        }
    }
    let has = |name: &str| has_option(&scan.option_list, name);
    (!(has("threshold") && has("privacy_unit_column")) && !reads_a_policy).then(|| {
        "SELECT WITH AGGREGATION_THRESHOLD must query at least one table with privacy policy or \
         specify threshold and privacy_unit_column options."
            .to_string()
    })
}

fn missing_privacy_unit_column(
    scan: &r::DifferentialPrivacyAggregateScan,
    reads_a_policy: bool,
) -> Option<Error> {
    (!has_option(&scan.option_list, "privacy_unit_column") && !reads_a_policy).then(|| {
        Error::product_restriction(
            Some(crate::error::Span::new(0, 0)),
            "A SELECT WITH DIFFERENTIAL_PRIVACY query must query data with a specified privacy \
             unit column",
        )
    })
}

fn rejected_differential_privacy_value(
    scan: &r::DifferentialPrivacyAggregateScan,
    reads_a_policy: bool,
) -> Option<Error> {
    let rejection = scan
        .option_list
        .iter()
        .find_map(option_value_error)
        .or_else(|| {
            if reads_a_policy {
                return None;
            }
            ["EPSILON", "DELTA"]
                .into_iter()
                .find(|name| !has_option(&scan.option_list, name))
                .map(unset_option)
        })?;
    Some(Error::product_restriction(None, rejection))
}

fn non_literal_threshold_value(scan: &r::AggregationThresholdAggregateScan) -> Option<Error> {
    scan.option_list
        .iter()
        .any(|option| {
            option.name.eq_ignore_case("threshold")
                && !matches!(option.value, r::Expr::Literal { .. })
        })
        .then(|| {
            Error::product_restriction(
                None,
                "Aggregation threshold option must be an INT64 literal.",
            )
        })
}

fn privacy_policy_entries<'a>(nodes: impl Iterator<Item = r::visit::Node<'a>>) -> Vec<&'a str> {
    let mut entries = Vec::new();
    for node in nodes {
        if let r::visit::Node::WithEntry(entry) = node
            && reads_privacy_policy(&entry.subquery, &entries)
        {
            entries.push(entry.name.as_str());
        }
    }
    entries
}
