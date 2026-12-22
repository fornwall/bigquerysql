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

fn grouping_columns(count: usize) -> String {
    let columns: Vec<_> = (0..count).map(|i| format!("c{i}")).collect();
    columns.join(",")
}

fn count_grouped_by(grouping: &str) -> String {
    let columns: Vec<_> = (0..70).map(|i| format!("1 AS c{i}")).collect();
    let columns = columns.join(",");
    format!("SELECT COUNT(*) AS n FROM (SELECT {columns}) GROUP BY {grouping}")
}

fn assert_grouping_set_error(sql: &str, expected: &str) {
    let error = bigquerysql::analyze(sql, &super::catalog()).err();
    let error = error.map(|error| {
        assert_eq!(error.position(), None, "`{sql}`: {error:?}");
        error.to_string()
    });
    assert_eq!(error.unwrap_or_default(), expected, "`{sql}`");
}

/// Dry runs of 2026-12-22, as in the next test.
#[test]
fn a_statement_with_a_rollup_or_cube_has_limits_on_its_expansion() {
    let sets = |n| format!("At most 4096 grouping sets are allowed, but {n} were provided");
    let columns_to_expand = "At most 62 distinct columns are allowed in grouping sets, but 63 were \
                             provided";
    let too_many_columns = |n| {
        format!(
            "Too many distinct columns in GROUPING SETS, ROLLUP or CUBE. Maximum supported is 50. \
             Query uses {n}."
        )
    };
    let too_many_sets = "Too many grouping sets in GROUPING SETS, ROLLUP or CUBE. Maximum \
                         supported is 4096";
    let cube_elements = "Cube can not have more than 31 elements";
    let c = grouping_columns;
    let repeated = |n| vec!["c0"; n].join(",");
    for (grouping, expected) in [
        (format!("CUBE({})", c(12)), String::new()),
        (format!("CUBE({})", c(13)), sets("8192")),
        (format!("CUBE({})", repeated(13)), sets("8192")),
        (format!("CUBE({})", c(31)), sets("2147483648")),
        (format!("CUBE({})", c(32)), cube_elements.to_owned()),
        (format!("CUBE({})", c(63)), columns_to_expand.to_owned()),
        (format!("CUBE(({}), c1)", c(40)), String::new()),
        (format!("ROLLUP({})", c(50)), String::new()),
        (format!("ROLLUP({})", c(51)), too_many_columns(51)),
        (format!("ROLLUP({})", c(62)), too_many_columns(62)),
        (format!("ROLLUP({})", c(63)), columns_to_expand.to_owned()),
        (format!("GROUPING SETS(CUBE({}), c12)", c(12)), sets("4097")),
        (
            format!("GROUPING SETS(CUBE({}), CUBE({}))", c(13), c(32)),
            sets("8192"),
        ),
        (
            format!("GROUPING SETS(ROLLUP(c0), {})", repeated(4097)),
            sets("4098"),
        ),
        (
            format!("GROUPING SETS({}, ROLLUP(c0))", c(63)),
            columns_to_expand.to_owned(),
        ),
        (format!("GROUPING SETS({})", repeated(4096)), String::new()),
        (
            format!("GROUPING SETS({})", repeated(4097)),
            too_many_sets.to_owned(),
        ),
        (format!("GROUPING SETS({})", c(63)), too_many_columns(63)),
        (
            format!("GROUPING SETS({}, {})", c(51), repeated(4097)),
            too_many_sets.to_owned(),
        ),
        (c(51), String::new()),
    ] {
        assert_grouping_set_error(&count_grouped_by(&grouping), &expected);
    }
}

#[test]
fn grouping_sets_expand_before_other_rules_and_are_limited_with_the_query_rules() {
    let too_many_to_expand = "At most 4096 grouping sets are allowed, but 8192 were provided";
    let too_many_columns = "Too many distinct columns in GROUPING SETS, ROLLUP or CUBE. Maximum \
                            supported is 50. Query uses 51.";
    let cube = &count_grouped_by(&format!("CUBE({})", grouping_columns(13)));
    let rollup = &count_grouped_by(&format!("ROLLUP({})", grouping_columns(51)));
    let null_order = "SELECT ARRAY_LENGTH(ARRAY_AGG(x ORDER BY x DESC NULLS FIRST)) AS n FROM t";
    let null_order_error =
        "NULLS FIRST not supported with descending sort order in aggregate functions.";
    for (sql, expected) in [
        (
            format!("CREATE TABLE d.t (n INT64 HIDDEN) AS {cube}"),
            too_many_to_expand,
        ),
        (
            format!("CREATE MATERIALIZED VIEW d.v (n) AS {cube}"),
            too_many_to_expand,
        ),
        (
            format!("CREATE TABLE d.t AS SELECT AS VALUE n FROM ({cube})"),
            too_many_to_expand,
        ),
        (
            format!("@{{a=1}} CREATE VIEW d.v AS {cube}"),
            too_many_to_expand,
        ),
        (
            format!("CREATE FUNCTION d.f() AS (({cube}))"),
            too_many_to_expand,
        ),
        (format!("{rollup} UNION ALL {cube}"), too_many_to_expand),
        (format!("{null_order} UNION ALL {cube}"), too_many_to_expand),
        (
            format!("{cube} UNION ALL SELECT x FROM t TABLESAMPLE RESERVOIR (1 ROWS)"),
            "Unsupported sampling method RESERVOIR for TABLESAMPLE.",
        ),
        (
            format!("CREATE TABLE d.t (n INT64 HIDDEN) AS {rollup}"),
            "HIDDEN columns are not supported",
        ),
        (
            format!("CREATE TABLE d.t AS SELECT n AS `a!` FROM ({rollup})"),
            "Illegal field name: a!",
        ),
        (format!("CREATE VIEW d.v AS {rollup}"), ""),
        (format!("CREATE FUNCTION d.f() AS (({rollup}))"), ""),
        (format!("{rollup} UNION ALL {null_order}"), too_many_columns),
        (format!("{null_order} UNION ALL {rollup}"), null_order_error),
        (
            format!("SELECT ARRAY_AGG(n ORDER BY n DESC NULLS FIRST) FROM ({rollup})"),
            too_many_columns,
        ),
        (
            rollup.replace("COUNT(*)", "ARRAY_AGG(c0 ORDER BY c0 DESC NULLS FIRST)"),
            null_order_error,
        ),
    ] {
        assert_grouping_set_error(&sql, expected);
    }
}
