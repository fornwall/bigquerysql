use super::*;

const MOST_GROUPING_SETS: usize = 4096;
const MOST_COLUMNS: usize = 50;
const MOST_COLUMNS_TO_EXPAND: usize = 62;
const MOST_CUBE_ELEMENTS: usize = 31;

/// Checks the limits that apply as BigQuery expands the lists of grouping sets, which it does if
/// the statement has a ROLLUP or CUBE.
pub(super) fn expansion_limits(stmt: &r::Statement) -> Result<()> {
    let lists: Vec<_> = nodes_except_options(r::visit::Node::Statement(stmt))
        .filter_map(|node| grouping_set_list(node.as_scan()?))
        .collect();
    let is_plain = |set: &r::GroupingSet| matches!(set, r::GroupingSet::Set(_));
    if lists.iter().all(|list| list.iter().all(is_plain)) {
        return Ok(());
    }
    lists.into_iter().try_for_each(list_expansion_limits)
}

/// Checks the limits on the grouping sets that one aggregation computes.
pub(super) fn aggregation_limits(scan: &r::Scan) -> Result<()> {
    let Some(list) = grouping_set_list(scan) else {
        return Ok(());
    };
    if list.len() > MOST_GROUPING_SETS {
        return reject(format!(
            "Too many grouping sets in GROUPING SETS, ROLLUP or CUBE. Maximum supported is \
             {MOST_GROUPING_SETS}"
        ));
    }
    let columns = distinct_grouping_columns(list);
    if columns > MOST_COLUMNS {
        return reject(format!(
            "Too many distinct columns in GROUPING SETS, ROLLUP or CUBE. Maximum supported is \
             {MOST_COLUMNS}. Query uses {columns}."
        ));
    }
    Ok(())
}

fn list_expansion_limits(list: &[r::GroupingSet]) -> Result<()> {
    let grouping_set_limit = |sets: usize| {
        if sets <= MOST_GROUPING_SETS {
            return Ok(());
        }
        reject(format!(
            "At most {MOST_GROUPING_SETS} grouping sets are allowed, but {sets} were provided"
        ))
    };
    grouping_set_limit(list.len())?;
    let columns = distinct_grouping_columns(list);
    if columns > MOST_COLUMNS_TO_EXPAND {
        return reject(format!(
            "At most {MOST_COLUMNS_TO_EXPAND} distinct columns are allowed in grouping sets, but \
             {columns} were provided"
        ));
    }
    let mut sets = 0;
    for set in list {
        sets += match set {
            r::GroupingSet::Set(_) => 1,
            r::GroupingSet::Rollup(elements) => elements.len() + 1,
            r::GroupingSet::Cube(elements) if elements.len() > MOST_CUBE_ELEMENTS => {
                return reject(format!(
                    "Cube can not have more than {MOST_CUBE_ELEMENTS} elements"
                ));
            }
            r::GroupingSet::Cube(elements) => 1 << elements.len(),
        };
        grouping_set_limit(sets)?;
    }
    Ok(())
}

fn grouping_set_list(scan: &r::Scan) -> Option<&[r::GroupingSet]> {
    Some(&scan.aggregate_base()?.grouping_set_list)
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
