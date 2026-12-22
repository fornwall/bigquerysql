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
