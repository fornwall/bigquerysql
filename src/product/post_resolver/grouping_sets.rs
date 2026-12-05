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

#[cfg(test)]
mod tests {
    use crate::catalog::SimpleCatalog;

    fn columns(n: usize) -> String {
        (0..n)
            .map(|i| format!("c{i}"))
            .collect::<Vec<_>>()
            .join(",")
    }

    fn selecting(n: usize) -> String {
        let list = (0..n)
            .map(|i| format!("1 AS c{i}"))
            .collect::<Vec<_>>()
            .join(",");
        format!("SELECT COUNT(*) AS n FROM (SELECT {list})")
    }

    fn refusal(sql: &str) -> Option<String> {
        match crate::analyze(sql, &SimpleCatalog::new()) {
            Ok(_) => None,
            Err(error) => {
                assert_eq!(
                    error.position(),
                    None,
                    "every grouping-set size limit is a BigQuery post-resolver rule and carries \
                     no `at [L:C]`; `{sql}` answered {error:?}"
                );
                Some(error.bigquery_string())
            }
        }
    }

    #[test]
    fn a_rollup_or_cube_is_counted_expanded_and_after_the_distinct_column_limit() {
        for (width, group_by, refused) in [
            (51, format!("CUBE({})", columns(12)), None),
            (
                51,
                format!("CUBE({})", columns(13)),
                Some("At most 4096 grouping sets are allowed, but 8192 were provided"),
            ),
            (
                51,
                format!("CUBE({})", columns(14)),
                Some("At most 4096 grouping sets are allowed, but 16384 were provided"),
            ),
            (
                51,
                format!("CUBE({})", ["c0"; 13].join(",")),
                Some("At most 4096 grouping sets are allowed, but 8192 were provided"),
            ),
            (51, "CUBE(c0,c0)".to_owned(), None),
            (51, format!("ROLLUP({})", columns(50)), None),
            (
                51,
                format!("GROUPING SETS(CUBE({}), c12)", columns(12)),
                Some("At most 4096 grouping sets are allowed, but 4097 were provided"),
            ),
            (
                51,
                format!("GROUPING SETS(CUBE({0}), CUBE({0}))", columns(12)),
                Some("At most 4096 grouping sets are allowed, but 8192 were provided"),
            ),
            (
                51,
                format!("GROUPING SETS(ROLLUP({}), c12)", columns(12)),
                None,
            ),
            (70, format!("ROLLUP({})", columns(50)), None),
            (
                70,
                format!("CUBE({})", columns(51)),
                Some(
                    "At most 50 distinct columns are allowed in grouping sets, but 51 were \
                      provided",
                ),
            ),
            (
                70,
                format!("CUBE({})", columns(64)),
                Some(
                    "At most 50 distinct columns are allowed in grouping sets, but 64 were \
                      provided",
                ),
            ),
            (
                70,
                format!("ROLLUP({})", columns(51)),
                Some(
                    "At most 50 distinct columns are allowed in grouping sets, but 51 were \
                      provided",
                ),
            ),
            (70, format!("GROUPING SETS({})", columns(50)), None),
            (
                70,
                format!("GROUPING SETS({})", columns(51)),
                Some(
                    "At most 50 distinct columns are allowed in grouping sets, but 51 were \
                      provided",
                ),
            ),
        ] {
            let sql = format!("{} GROUP BY {group_by}", selecting(width));
            assert_eq!(
                refusal(&sql).as_deref(),
                refused,
                "dry runs against bigquerytest-503519, 2026-08-21: a ROLLUP or CUBE anywhere in \
                 the list makes BigQuery count it expanded — CUBE of n is 2^n even with repeats, \
                 ROLLUP of n is n+1, a plain item is 1 — and refuse past 4096; 50 distinct \
                 grouping columns are accepted and 51 refused, and `CUBE` of 64 is refused for \
                 its columns rather than its 2^64 sets, so the column limit is read first. `{sql}`"
            );
        }
    }

    #[test]
    fn a_list_of_plain_sets_is_measured_by_what_is_written() {
        let sets = |n: usize| vec!["c0"; n].join(",");
        for (written, refused) in [
            (4096, None),
            (
                4097,
                Some("At most 4096 grouping sets are allowed, but 4097 were provided"),
            ),
        ] {
            let sql = format!("{} GROUP BY GROUPING SETS({})", selecting(1), sets(written));
            assert_eq!(
                refusal(&sql).as_deref(),
                refused,
                "dry runs against bigquerytest-503519, 2026-08-21: with no ROLLUP or CUBE the \
                 list is counted as written, duplicates uncollapsed. `{written}` written sets"
            );
        }
    }
}
