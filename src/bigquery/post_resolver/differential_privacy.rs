use super::*;
use crate::bigquery::privacy_option::{option_value_error, reads_privacy_policy, unset_option};
use crate::resolved::visit::Node;

/// Checks the options of one of the statement's differential privacy queries that BigQuery reads
/// only to run it.
pub(super) fn option_values(
    stmt: &r::Statement,
    scan: &r::DifferentialPrivacyAggregateScan,
) -> Result<()> {
    let options = &scan.option_list;
    reject_if(options.iter().find_map(option_value_error))?;
    let is_unset = |name: &&str| !has_option(options, name);
    match ["EPSILON", "DELTA"].into_iter().find(is_unset) {
        Some(name) if !reads_privacy_policy(&scan.input, &privacy_policy_entries(stmt)) => {
            Err(invalid!("{}", unset_option(name)))
        }
        _ => Ok(()),
    }
}

fn privacy_policy_entries(stmt: &r::Statement) -> Vec<&str> {
    let mut entries = Vec::new();
    for (node, _) in nodes_through_called_bodies(stmt) {
        if let Node::WithEntry(entry) = node
            && reads_privacy_policy(&entry.subquery, &entries)
        {
            entries.push(entry.name.as_str());
        }
    }
    entries
}
