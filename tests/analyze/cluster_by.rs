use super::{assert_outcomes, assert_outcomes_with, catalog, rejected, rejected_with};
use bigquerysql::{AnalyzeOptions, TemporaryTableHolder};

fn in_a_script() -> AnalyzeOptions {
    AnalyzeOptions::default().with_temporary_table_holder(TemporaryTableHolder::ScriptOrSession)
}

const A_LONE_TEMPORARY_TABLE_WANTS_A_SCRIPT: &str =
    "Use of CREATE TEMPORARY TABLE requires a script or session";

#[test]
fn a_temporary_table_meets_the_rules_only_in_a_script() {
    let per_rule = [
        ("(a INT64, s STRUCT<q INT64>)", "CLUSTER BY s.q"),
        ("(a INTERVAL)", "CLUSTER BY a"),
        ("(a ARRAY<INT64>)", "CLUSTER BY a"),
        ("(a STRUCT<z INT64>)", "CLUSTER BY a"),
        ("(a BYTES)", "CLUSTER BY a"),
        ("(a TIME)", "CLUSTER BY a"),
        (
            "(a INT64, b INT64, c INT64, d INT64, e INT64)",
            "CLUSTER BY a, b, c, d, e",
        ),
        ("(a INT64, b INT64)", "CLUSTER BY a, a"),
        ("(a INT64)", "OPTIONS(description='x', description='y')"),
        ("(a INT64)", "OPTIONS(use_longest_match=true)"),
        (
            "(a INT64 OPTIONS(description='x', description='y'))",
            "CLUSTER BY a",
        ),
        ("(a INT64 OPTIONS(kms_key_name='x'))", "CLUSTER BY a"),
        (
            "(a INT64, PRIMARY KEY (a) NOT ENFORCED OPTIONS(description='x'))",
            "CLUSTER BY a",
        ),
        ("(a INT64, PRIMARY KEY (a))", "CLUSTER BY a"),
        ("(a INT64, FOREIGN KEY (a) REFERENCES KeyValue(Key))", ""),
    ];
    // Each statement is refused; a lone TEMP spelling is refused ahead of every rule, and a
    // script's TEMP spelling meets a rule again.
    for (columns, tail) in per_rule {
        rejected(&format!("CREATE TABLE t1 {columns} {tail}"));
        let temporary = format!("CREATE TEMP TABLE t1 {columns} {tail}");
        assert_outcomes(&[(&temporary, A_LONE_TEMPORARY_TABLE_WANTS_A_SCRIPT)]);
        rejected_with(&catalog(), &temporary, &in_a_script());
    }
    for (control, temporary) in [
        (
            "CREATE TABLE t1 AS SELECT SAFE.SUM(n) AS x FROM UNNEST([1,2]) AS n",
            "CREATE TEMP TABLE t1 AS SELECT SAFE.SUM(n) AS x FROM UNNEST([1,2]) AS n",
        ),
        (
            "CREATE TABLE t1 AS SELECT COUNT(DISTINCT [n]) AS x FROM UNNEST([1,2]) AS n",
            "CREATE TEMP TABLE t1 AS SELECT COUNT(DISTINCT [n]) AS x FROM UNNEST([1,2]) AS n",
        ),
        (
            "CREATE TABLE t1 AS SELECT SUM(x HAVING MAX y) AS x \
             FROM UNNEST([STRUCT(1 AS x, 2 AS y)])",
            "CREATE TEMP TABLE t1 AS SELECT SUM(x HAVING MAX y) AS x \
             FROM UNNEST([STRUCT(1 AS x, 2 AS y)])",
        ),
        (
            "CREATE TABLE t1 AS SELECT BIT_AND(DISTINCT n) OVER () AS y FROM UNNEST([1,2]) AS n",
            "CREATE TEMP TABLE t1 AS SELECT BIT_AND(DISTINCT n) OVER () AS y FROM UNNEST([1,2]) \
             AS n",
        ),
        (
            "CREATE TABLE t1 CLUSTER BY a, a AS SELECT 1 AS a, 1 AS b",
            "CREATE TEMP TABLE t1 CLUSTER BY a, a AS SELECT 1 AS a, 1 AS b",
        ),
    ] {
        rejected(control);
        assert_outcomes(&[(temporary, A_LONE_TEMPORARY_TABLE_WANTS_A_SCRIPT)]);
        rejected_with(&catalog(), temporary, &in_a_script());
    }
    assert_outcomes_with(
        &catalog(),
        &in_a_script(),
        &[
            (
                "CREATE TEMP TABLE t1 (a INT64, b INT64) CLUSTER BY a, a",
                "Field can only appear once in clustering fields. Invalid field: a.",
            ),
            (
                "CREATE TEMP TABLE t1 (a ARRAY<INT64>) CLUSTER BY a",
                "CLUSTER BY columns may only have simple types, but column a has type ARRAY<INT64>",
            ),
            (
                "CREATE TEMP TABLE t1 (a INT64, PRIMARY KEY (a))",
                "Enforcement of primary keys is not supported",
            ),
            (
                "CREATE TEMP TABLE t1 (ts TIMESTAMP) PARTITION BY DATE(ts) CLUSTER BY _PARTITIONDATE",
                "In the CLUSTER BY list, _partitiondate is not a regular column. Clustering by \
             pseudo-columns is not supported",
            ),
            (
                "CREATE TEMP TABLE t1 (a INT64) OPTIONS(description='x', description='y')",
                "OPTIONS on temporary tables are not supported",
            ),
        ],
    );
    assert_outcomes_with(
        &catalog(),
        &in_a_script(),
        &[
            (
                "CREATE TEMP TABLE t1 (a INT64, a INT64)",
                "Duplicate column name a in CREATE TABLE at [1:32]",
            ),
            (
                "CREATE TEMP TABLE t1 (a INT64, b INT64) CLUSTER BY 1",
                "CLUSTER BY expression must not be constant at [1:52]",
            ),
            (
                "CREATE TEMP TABLE t1 (a INT64, s STRUCT<q INT64>) CLUSTER BY s.zz",
                "Field name zz does not exist in STRUCT<q INT64> at [1:64]",
            ),
        ],
    );
}

#[test]
fn cluster_by_takes_at_most_four_entries() {
    assert_outcomes_with(
        &catalog(),
        &AnalyzeOptions::default(),
        &[(
            "CREATE TABLE sq_scratch.b_cl_probe CLUSTER BY a, b, c, d, e AS SELECT 1 AS a, 1 AS b, \
             1 AS c, 1 AS d, INTERVAL 1 DAY AS e",
            "Use of INTERVAL type as a CLUSTER BY column is not supported",
        )],
    );
}
