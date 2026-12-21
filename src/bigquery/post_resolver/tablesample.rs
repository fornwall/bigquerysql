use super::*;
use crate::ascii::AsciiCase as _;

pub(super) fn tablesample_method(stmt: &r::Statement, checking: Checking) -> Result<()> {
    let only_reservoir_is_rejected = checking == Checking::ViewBodyOnRead;
    for node in nodes_except_options(r::visit::Node::Statement(stmt)) {
        let Some(r::Scan::Sample(sample)) = node.as_scan() else {
            continue;
        };
        let rejected = if only_reservoir_is_rejected {
            sample.method == "reservoir"
        } else {
            sample.method != "system"
        };
        if rejected {
            return reject(format!(
                "Unsupported sampling method {} for TABLESAMPLE.",
                sample.method.to_upper()
            ));
        }
    }
    Ok(())
}

/// The rejections of a SYSTEM sample BigQuery checks once it has read the sampled input.
pub(super) fn tablesample_shape(sample: &r::SampleScan) -> Result<()> {
    if sample.unit != r::SampleUnit::Percent {
        return reject("Units for SYSTEM sampling must be PERCENT.");
    }
    if sample.repeatable_argument.is_some() {
        return reject("REPEATABLE clause is unsupported.");
    }
    if sample.weight_column.is_some() {
        return reject("WITH WEIGHT is unsupported with TABLESAMPLE.");
    }
    if !matches!(*sample.input_scan, r::Scan::Table(_)) {
        return reject("TABLESAMPLE SYSTEM can only be applied directly to base tables.");
    }
    Ok(())
}
