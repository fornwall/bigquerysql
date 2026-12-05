use super::*;

const MOST_DISTINCT_COLUMNS: usize = 50;
const MOST_GROUPING_SETS: u64 = 4096;

pub(super) fn grouping_set_size_limits(nodes: &Nodes<'_>) -> Result<()> {
    for node in nodes.in_the_statement() {
        let Some(list) = grouping_set_list(node) else {
            continue;
        };
        if list.is_empty() {
            continue;
        }
        let columns = distinct_grouping_columns(list);
        if columns > MOST_DISTINCT_COLUMNS {
            return refuse(format!(
                "At most {MOST_DISTINCT_COLUMNS} distinct columns are allowed in grouping sets, \
                 but {columns} were provided"
            ));
        }
        let sets = grouping_sets(list);
        if sets > MOST_GROUPING_SETS {
            return refuse(format!(
                "At most {MOST_GROUPING_SETS} grouping sets are allowed, but {sets} were provided"
            ));
        }
    }
    Ok(())
}

fn grouping_set_list(node: r::visit::Node<'_>) -> Option<&[r::GroupingSet]> {
    let base = match node.as_scan()? {
        r::Scan::Aggregate(scan) => &scan.base,
        r::Scan::DifferentialPrivacyAggregate(scan) => &scan.base,
        r::Scan::AggregationThresholdAggregate(scan) => &scan.base,
        _ => return None,
    };
    Some(&base.grouping_set_list)
}

fn distinct_grouping_columns(list: &[r::GroupingSet]) -> usize {
    let mut ids: Vec<usize> = Vec::new();
    let mut push = |exprs: &[r::Expr]| {
        ids.extend(exprs.iter().filter_map(|expr| match expr {
            r::Expr::ColumnRef { column, .. } => Some(column.id),
            _ => None,
        }));
    };
    for set in list {
        match set {
            r::GroupingSet::Set(exprs) => push(exprs),
            r::GroupingSet::Rollup(batches) | r::GroupingSet::Cube(batches) => {
                for batch in batches {
                    push(&batch.column_list);
                }
            }
        }
    }
    ids.sort_unstable();
    ids.dedup();
    ids.len()
}

fn grouping_sets(list: &[r::GroupingSet]) -> u64 {
    list.iter().fold(0, |total, set| {
        let of_this_one = match set {
            r::GroupingSet::Set(_) => 1,
            r::GroupingSet::Rollup(batches) => batches.len() as u64 + 1,
            r::GroupingSet::Cube(batches) => u32::try_from(batches.len())
                .ok()
                .and_then(|written| 1_u64.checked_shl(written))
                .unwrap_or(u64::MAX),
        };
        total.saturating_add(of_this_one)
    })
}
