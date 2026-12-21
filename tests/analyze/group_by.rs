use super::{catalog, resolved, tree};
use bigquerysql::dialect::ErrorExt as _;

#[test]
fn select_distinct_groups_by_the_projected_output() {
    assert_eq!(
        resolved("SELECT ALL x FROM t").trim_end(),
        resolved("SELECT x FROM t").trim_end(),
    );
    let one = resolved("SELECT DISTINCT x FROM t");
    assert!(one.contains("AggregateScan [$distinct.x#"));
    assert!(one.contains("x#") && one.contains(":= ColumnRef("));
}

#[test]
fn a_field_path_written_twice_in_group_by_is_one_grouping_key() {
    for (sql, key) in [
        (
            "SELECT COUNT(*) AS n FROM KeyValue GROUP BY Key, Key",
            "group_by: Key#4 := ColumnRef(KeyValue.Key#1) [INT64]",
        ),
        (
            "SELECT COUNT(*) AS n FROM nested GROUP BY st.a, st.a",
            "group_by: a#4 := GetStructField(ColumnRef(nested.st#2) \
             [STRUCT<a INT64, b STRING>], 0) [INT64]",
        ),
        (
            "SELECT COUNT(*) AS n FROM protos GROUP BY p.key, p.key",
            "group_by: key#3 := GetProtoField(ColumnRef(protos.p#1) \
             [`pkg.TestMessage`], key) [INT64]",
        ),
        (
            "SELECT COUNT(*) AS n FROM protos GROUP BY p.(pkg.ext), p.(pkg.ext)",
            "group_by: $groupbycol1#3 := GetProtoField(ColumnRef(protos.p#1) \
             [`pkg.TestMessage`], ext) [STRING]",
        ),
        (
            "CREATE TABLE FUNCTION tf(n INT64) AS \
             SELECT COUNT(*) AS c FROM KeyValue GROUP BY n, n",
            "group_by: n#4 := ArgumentRef(n) [INT64]",
        ),
    ] {
        let dump = resolved(sql);
        assert!(dump.contains(key), "for `{sql}`:\n{dump}");
        assert_eq!(dump.matches("group_by:").count(), 1, "for `{sql}`:\n{dump}");
    }
}

#[test]
fn a_group_by_ordinal_resolves_to_the_select_alias() {
    let by_ordinal = resolved("SELECT Key AS k FROM KeyValue GROUP BY 1");
    let by_alias = resolved("SELECT Key AS k FROM KeyValue GROUP BY k");
    assert_eq!(by_ordinal, by_alias);
    assert_eq!(
        by_ordinal.trim_end(),
        "\
QueryStmt
  output_columns:
    k := $groupby.k#3 [INT64]
  ProjectScan [$groupby.k#3]
    AggregateScan [$groupby.k#3]
      group_by: k#3 := ColumnRef(KeyValue.Key#1) [INT64]
      TableScan(KeyValue) [KeyValue.Key#1] column_index_list=[0]",
    );
}

#[test]
fn distinct_needs_a_groupable_argument_in_two_layers() {
    assert!(
        tree(&catalog(), "SELECT MIN(DISTINCT st) FROM nested")
            .unwrap_err()
            .upstream_string()
            .starts_with("ERROR: MIN is not defined for arguments of type STRUCT<"),
    );
}

#[test]
fn aggregate_result_types() {
    for (sql, want) in [
        ("SELECT SUM(Key) AS v FROM KeyValue", "INT64"),
        ("SELECT AVG(Key) AS v FROM KeyValue", "FLOAT64"),
        ("SELECT MIN(Key) AS v FROM KeyValue", "INT64"),
        ("SELECT MIN(Value) AS v FROM KeyValue", "STRING"),
        ("SELECT MAX(Value) AS v FROM KeyValue", "STRING"),
        ("SELECT COUNT(Value) AS v FROM KeyValue", "INT64"),
        ("SELECT COUNT(*) AS v FROM KeyValue", "INT64"),
        ("SELECT ANY_VALUE(Value) AS v FROM KeyValue", "STRING"),
        ("SELECT COUNTIF(Key > 0) AS v FROM KeyValue", "INT64"),
        ("SELECT LOGICAL_AND(Key > 0) AS v FROM KeyValue", "BOOL"),
        ("SELECT LOGICAL_OR(Key > 0) AS v FROM KeyValue", "BOOL"),
    ] {
        let dump = resolved(sql);
        let line = dump
            .lines()
            .find(|l| l.trim_start().starts_with("v := "))
            .unwrap_or_else(|| panic!("no output column line for `{sql}` in\n{dump}"));
        assert!(line.ends_with(&format!("[{want}]")), "{sql}: {line}");
    }
}

fn grouping_set_refusal(sql: &str) -> Option<String> {
    let error = bigquerysql::analyze(sql, &super::catalog()).err()?;
    assert_eq!(error.position(), None, "`{sql}`: {error:?}");
    Some(error.to_string())
}

fn grouping_columns(n: usize) -> String {
    (0..n)
        .map(|i| format!("c{i}"))
        .collect::<Vec<_>>()
        .join(",")
}

fn counting_over(width: usize) -> String {
    let list = (0..width)
        .map(|i| format!("1 AS c{i}"))
        .collect::<Vec<_>>()
        .join(",");
    format!("SELECT COUNT(*) AS n FROM (SELECT {list})")
}

#[test]
fn a_rollup_or_cube_is_counted_expanded_after_the_distinct_column_limit() {
    let sets = |n| format!("At most 4096 grouping sets are allowed, but {n} were provided");
    let columns = |n| {
        format!("At most 50 distinct columns are allowed in grouping sets, but {n} were provided")
    };
    let c = grouping_columns;
    for (width, group_by, refused) in [
        (51, format!("CUBE({})", c(12)), None),
        (51, format!("CUBE({})", c(13)), Some(sets(8192))),
        (51, format!("CUBE({})", c(14)), Some(sets(16384))),
        (
            51,
            format!("CUBE({})", ["c0"; 13].join(",")),
            Some(sets(8192)),
        ),
        (51, "CUBE(c0,c0)".to_owned(), None),
        (51, format!("ROLLUP({})", c(50)), None),
        (
            51,
            format!("GROUPING SETS(CUBE({}), c12)", c(12)),
            Some(sets(4097)),
        ),
        (
            51,
            format!("GROUPING SETS(CUBE({0}), CUBE({0}))", c(12)),
            Some(sets(8192)),
        ),
        (51, format!("GROUPING SETS(ROLLUP({}), c12)", c(12)), None),
        (70, format!("CUBE({})", c(51)), Some(columns(51))),
        (70, format!("CUBE({})", c(64)), Some(columns(64))),
        (70, format!("ROLLUP({})", c(51)), Some(columns(51))),
        (70, format!("GROUPING SETS({})", c(50)), None),
        (70, format!("GROUPING SETS({})", c(51)), Some(columns(51))),
    ] {
        let sql = format!("{} GROUP BY {group_by}", counting_over(width));
        assert_eq!(
            grouping_set_refusal(&sql),
            refused,
            "dry runs 2026-08-21: CUBE of n counts 2^n sets even with repeats, ROLLUP of n \
             counts n+1, and the column limit is read first. `{sql}`"
        );
    }
}

#[test]
fn a_list_of_plain_grouping_sets_is_counted_as_written() {
    let sql = |n| {
        let sets = vec!["c0"; n].join(",");
        format!("{} GROUP BY GROUPING SETS({sets})", counting_over(1))
    };
    assert_eq!(grouping_set_refusal(&sql(4096)), None);
    assert_eq!(
        grouping_set_refusal(&sql(4097)).as_deref(),
        Some("At most 4096 grouping sets are allowed, but 4097 were provided"),
        "dry runs 2026-08-21: duplicates are not collapsed"
    );
}
