use super::{analyzed, rejected};
use bigquerysql::ErrorKind;
use bigquerysql::resolved as r;

fn over_rows(measures: &str) -> String {
    format!(
        "SELECT * FROM (SELECT 1 AS x, 2 AS y, 'a' AS s) MATCH_RECOGNIZE(ORDER BY s MEASURES \
         {measures} PATTERN (A B) DEFINE A AS x < 10, B AS y >= 10)"
    )
}

#[test]
fn a_measures_aggregate_ranges_over_its_pattern_variable() {
    // every column an aggregate reads, its ORDER BY and GROUP BY included, picks the range
    for (measures, groups) in [
        ("ARRAY_AGG(1 ORDER BY A.x) AS m", vec![Some("A")]),
        ("MAX(A.x) + MIN(B.y) AS m", vec![Some("A"), Some("B")]),
        ("MAX(x) + MAX(MIN(x) GROUP BY y) AS m", vec![None]),
        ("COUNT(*) + MAX(b.x) AS m", vec![None, Some("B")]),
    ] {
        let sql = over_rows(measures);
        let statement = analyzed(&sql);
        let pinned: Vec<Option<&str>> = r::visit::Node::Statement(&statement)
            .descendants()
            .find_map(|node| match node.as_scan() {
                Some(r::Scan::MatchRecognize(scan)) => Some(
                    scan.measure_group_list
                        .iter()
                        .map(|group| group.pattern_variable_ref.as_deref())
                        .collect(),
                ),
                _ => None,
            })
            .expect("the statement holds a MATCH_RECOGNIZE");
        assert_eq!(pinned, groups, "for `{sql}`");
    }
}

#[test]
fn multi_level_aggregation_over_a_pattern_variable_is_unsupported() {
    // BigQuery fails internally on these (error 80038528), and no nesting refusal answers first
    for measures in [
        "MAX(MIN(A.x) GROUP BY A.y) AS m",
        "MAX(MIN(1) GROUP BY A.y) AS m",
        "ARRAY_AGG(MIN(A.x) IGNORE NULLS GROUP BY A.y) AS m",
        "MAX(SUM(A.x) WHERE A.x > 0 GROUP BY A.y) AS m",
        "MAX(A.y + SUM(A.y + MIN(A.x) GROUP BY A.x) GROUP BY A.y) AS m",
        "MAX(y + SUM(y + MIN(x) GROUP BY x) GROUP BY y) + \
         MAX(B.y + SUM(B.y + MIN(B.x) GROUP BY B.x) GROUP BY B.y) AS m",
    ] {
        let sql = over_rows(measures);
        let error = rejected(&sql);
        assert!(
            error.kind() == ErrorKind::Unsupported
                && error.message().contains("ranges over a pattern variable"),
            "for `{sql}`: {error:?}"
        );
    }
}
