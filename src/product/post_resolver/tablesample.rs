use super::*;

pub(super) fn tablesample_method(stmt: &r::Statement, checking: Checking) -> Result<()> {
    let only_reservoir_is_refused = checking == Checking::ViewBodyOnRead;
    for sample in samples(nodes_a_rule_reads(r::visit::Node::Statement(stmt))) {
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

pub(super) fn tablesample_shape(nodes: &Nodes<'_>) -> Result<()> {
    for sample in samples(nodes.in_the_statement()) {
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
    }
    Ok(())
}

fn samples<'a>(
    nodes: impl Iterator<Item = r::visit::Node<'a>>,
) -> impl Iterator<Item = &'a r::SampleScan> {
    nodes.filter_map(|node| match node.as_scan() {
        Some(r::Scan::Sample(sample)) => Some(&**sample),
        _ => None,
    })
}
