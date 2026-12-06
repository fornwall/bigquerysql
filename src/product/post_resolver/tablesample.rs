use super::*;

pub(super) fn tablesample_method(stmt: &r::Statement, checking: Checking) -> Result<()> {
    let only_reservoir_is_refused = checking == Checking::ViewBodyOnRead;
    for node in nodes_a_rule_reads(r::visit::Node::Statement(stmt)) {
        let Some(r::Scan::Sample(sample)) = node.as_scan() else {
            continue;
        };
        let refused = if only_reservoir_is_refused {
            sample.method == "reservoir"
        } else {
            sample.method != "system"
        };
        if refused {
            return refuse(format!(
                "Unsupported sampling method {} for TABLESAMPLE.",
                sample.method.to_ascii_uppercase()
            ));
        }
    }
    Ok(())
}

/// The refusals of a SYSTEM sample BigQuery checks once it has read the sampled input.
pub(super) fn tablesample_shape(sample: &r::SampleScan) -> Result<()> {
    if sample.unit != r::SampleUnit::Percent {
        return refuse("Units for SYSTEM sampling must be PERCENT.");
    }
    if sample.repeatable_argument.is_some() {
        return refuse("REPEATABLE clause is unsupported.");
    }
    if sample.weight_column.is_some() {
        return refuse("WITH WEIGHT is unsupported with TABLESAMPLE.");
    }
    if !matches!(*sample.input_scan, r::Scan::Table(_)) {
        return refuse("TABLESAMPLE SYSTEM can only be applied directly to base tables.");
    }
    Ok(())
}
