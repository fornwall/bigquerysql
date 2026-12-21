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

/// Checks a sample once its input is checked, as BigQuery does.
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
    if !reads_table_directly(&sample.input_scan) {
        return reject("TABLESAMPLE SYSTEM can only be applied directly to base tables.");
    }
    Ok(())
}

/// Whether `scan` produces columns of a table's rows as they are stored.
fn reads_table_directly(mut scan: &r::Scan) -> bool {
    loop {
        scan = match scan {
            r::Scan::Table(_) => return true,
            r::Scan::Project(project) if project.exprs.is_empty() => &project.input,
            r::Scan::Sample(sample) => &sample.input_scan,
            r::Scan::With(with) => &with.query,
            _ => return false,
        };
    }
}
