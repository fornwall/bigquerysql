use super::{
    ACCEPTED_OUTRIGHT, assert_messages, assert_product_restrictions, assert_replies_with,
    assert_resolves, assert_service_replies, assert_unpositioned_messages, catalog, err,
};
use bigquerysql::Error;
use bigquerysql::analyze;
use bigquerysql::{
    AnalysisKind, AnalyzeOptions, analyze_with, service::session::TemporaryTableHolder,
};

#[test]
fn cluster_by_carries_bigquerys_own_type_rule() {
    assert_product_restrictions(&[
        (
            "CREATE TABLE sq_scratch.b_cl_probe (x ARRAY<INT64>) CLUSTER BY x",
            "CLUSTER BY columns may only have simple types, but column x has type ARRAY<INT64>",
        ),
        (
            "CREATE TABLE sq_scratch.b_cl_probe (x STRUCT<a INT64, b INT64, c INT64, d INT64>) \
             CLUSTER BY x",
            "CLUSTER BY columns may only have simple types, but column x has type STRUCT<a INT64, \
             b INT64, c INT64, ...>",
        ),
        (
            "CREATE TABLE sq_scratch.b_cl_probe (x STRUCT<`a b` INT64>) CLUSTER BY x",
            "CLUSTER BY columns may only have simple types, but column x has type STRUCT<`a b` \
             INT64>",
        ),
        (
            "CREATE TABLE sq_scratch.b_cl_probe (x BYTES) CLUSTER BY x",
            "Field x has type BYTES, which is not supported for clustering.",
        ),
        (
            "CREATE TABLE sq_scratch.b_cl_probe (x TIME) CLUSTER BY x",
            "Field x has type TIME, which is not supported for clustering.",
        ),
        (
            "CREATE TABLE sq_scratch.b_cl_probe (x INTERVAL) CLUSTER BY x",
            "Use of INTERVAL type as a CLUSTER BY column is not supported",
        ),
        (
            "CREATE TABLE sq_scratch.b_cl_probe (x ARRAY<INT64>, y INTERVAL) CLUSTER BY x, y",
            "CLUSTER BY columns may only have simple types, but column x has type ARRAY<INT64>",
        ),
        (
            "CREATE TABLE sq_scratch.b_cl_probe (x ARRAY<INT64>, y INTERVAL) CLUSTER BY y, x",
            "Use of INTERVAL type as a CLUSTER BY column is not supported",
        ),
        (
            "CREATE TABLE sq_scratch.b_cl_probe (x BYTES, y ARRAY<INT64>) CLUSTER BY x, y",
            "CLUSTER BY columns may only have simple types, but column y has type ARRAY<INT64>",
        ),
        (
            "CREATE TABLE sq_scratch.b_cl_probe (x INT64, y BYTES) CLUSTER BY x, y",
            "Field y has type BYTES, which is not supported for clustering.",
        ),
        (
            "CREATE TABLE sq_scratch.b_cl_probe (x ARRAY<INT64>) CLUSTER BY x AS SELECT [1] AS x",
            "CLUSTER BY columns may only have simple types, but column x has type ARRAY<INT64>",
        ),
    ]);
    for ty in [
        "INT64",
        "NUMERIC",
        "BIGNUMERIC",
        "BOOL",
        "STRING",
        "DATE",
        "DATETIME",
        "TIMESTAMP",
        "GEOGRAPHY",
    ] {
        let sql = format!("CREATE TABLE sq_scratch.b_cl_probe (x {ty}) CLUSTER BY x");
        assert!(analyze(&sql, &catalog()).is_ok(), "should resolve: `{sql}`");
    }
    assert_service_replies(&[
        (
            "CREATE TABLE sq_scratch.b_cl_probe (x ARRAY<INT64>, y FLOAT64) CLUSTER BY x, y",
            "CLUSTER BY expression may not be a floating point type at [1:78]",
        ),
        (
            "CREATE TABLE sq_scratch.b_cl_probe (x JSON, y ARRAY<INT64>) CLUSTER BY x, y",
            "CLUSTER BY expression must be groupable, but type is JSON at [1:72]",
        ),
        (
            "CREATE TABLE sq_scratch.b_cl_probe (x ARRAY<JSON>) CLUSTER BY x",
            "CLUSTER BY expression must be groupable, but type is ARRAY containing JSON at [1:63]",
        ),
    ]);
}

#[test]
fn cluster_by_collation_has_the_services_measured_precedence() {
    const COLLATION: &str =
        "Fields specified for clustering cannot have collation. Invalid field: x.";
    let cases = [
        (
            "CREATE TABLE sq_scratch.zz_clc (x STRING COLLATE 'und:ci') CLUSTER BY x",
            COLLATION,
        ),
        (
            "CREATE TABLE sq_scratch.zz_clc (x STRING) DEFAULT COLLATE 'und:ci' CLUSTER BY x",
            COLLATION,
        ),
        (
            "CREATE TABLE sq_scratch.zz_clc (x STRING COLLATE '') DEFAULT COLLATE 'und:ci' CLUSTER BY x",
            ACCEPTED_OUTRIGHT,
        ),
        (
            "CREATE TABLE sq_scratch.zz_clc (x STRING COLLATE 'und:ci', y BYTES) CLUSTER BY x, y",
            COLLATION,
        ),
        (
            "CREATE TABLE sq_scratch.zz_clc (x ARRAY<STRING COLLATE 'und:ci'>) CLUSTER BY x",
            "CLUSTER BY columns may only have simple types, but column x has type ARRAY<STRING>",
        ),
        (
            "CREATE TABLE sq_scratch.zz_clc (x STRING COLLATE 'und:ci', y STRING) CLUSTER BY x, UPPER(y)",
            "Entries in the CLUSTER BY clause must be column names",
        ),
        (
            "CREATE TABLE sq_scratch.zz_clc (x STRING COLLATE 'und:ci') CLUSTER BY x, x",
            "Field can only appear once in clustering fields. Invalid field: x.",
        ),
        (
            "CREATE TABLE sq_scratch.zz_clc (x STRING COLLATE 'und:ci', a INT64, b INT64, c INT64, d INT64) CLUSTER BY x, a, b, c, d",
            "5 clustering fields specified, exceeding the limit of 4.",
        ),
        (
            "CREATE TABLE sq_scratch.zz_clc (x STRING COLLATE 'und:ci') CLUSTER BY x OPTIONS(use_longest_match=true)",
            "Unsupported option 'use_longest_match' in table OPTIONS",
        ),
        (
            "CREATE TABLE sq_scratch.zz_clc (x STRING COLLATE 'und:ci', y STRING(MAX)) CLUSTER BY x",
            "Field 'y' has unsupported type parameter MAX",
        ),
        (
            "CREATE TABLE sq_scratch.zz_clc (x STRING COLLATE 'und:ci', `bad!name` INT64) CLUSTER BY x",
            "Illegal field name: bad!name",
        ),
        (
            "CREATE TABLE sq_scratch.zz_clc CLUSTER BY x AS SELECT COLLATE('a', 'und:ci') AS x",
            COLLATION,
        ),
        (
            "CREATE MATERIALIZED VIEW sq_scratch.zz_clc CLUSTER BY x AS SELECT COLLATE(name, 'und:ci') AS x FROM sq_scratch.gt_person",
            COLLATION,
        ),
    ];
    let actual: Vec<String> = cases
        .iter()
        .map(|(sql, _)| {
            analyze(sql, &catalog()).map_or_else(
                |error| error.message().to_string(),
                |_| ACCEPTED_OUTRIGHT.into(),
            )
        })
        .collect();
    let expected: Vec<String> = cases.iter().map(|(_, reply)| reply.to_string()).collect();
    assert_eq!(
        actual, expected,
        "each SQL and reply was a live dry run on 2026-08-08"
    );

    let unanswered_foreign_key = "CREATE TABLE sq_scratch.zz_clc (x STRING COLLATE 'und:ci', \
                                  FOREIGN KEY (x) REFERENCES sq_scratch.gt_person(name) NOT \
                                  ENFORCED) CLUSTER BY x";
    assert!(
        analyze(unanswered_foreign_key, &catalog()).is_ok(),
        "a live dry run on 2026-08-08 answered `Table sq_scratch.gt_person does not have Primary \
         Key constraints`; the collation rule must stand down where that catalog fact is \
         unanswered locally"
    );
}

#[test]
fn the_cluster_by_type_rule_stands_down_where_a_shape_rule_answers_first() {
    assert_messages(&[
        (
            "CREATE TABLE sq_scratch.b_cl_probe (a INT64, b INT64, c INT64, d INT64, e BYTES) \
             CLUSTER BY a, b, c, d, e",
            "5 clustering fields specified, exceeding the limit of 4.",
        ),
        (
            "CREATE TABLE sq_scratch.b_cl_probe (a INT64, b INT64, c INT64, d INT64, e INTERVAL) \
             CLUSTER BY a, b, c, d, e",
            "Use of INTERVAL type as a CLUSTER BY column is not supported",
        ),
    ]);
    {
        let sql = "CREATE TABLE sq_scratch.b_cl_probe (a BYTES, b INT64, c INT64, d INT64, e INT64, FOREIGN \
         KEY (b) REFERENCES KeyValue(Key) NOT ENFORCED) CLUSTER BY a, b, c, d, e";
        assert!(
            analyze(sql, &catalog()).is_ok(),
            "should stand down and resolve: `{sql}`"
        );
    }
    for sql in [
        "CREATE TABLE sq_scratch.b_cl_probe CLUSTER BY a, b, c, d, e, a AS SELECT b'x' AS a, 1 AS \
         b, 1 AS c, 1 AS d, 1 AS e",
        "CREATE TABLE sq_scratch.b_cl_probe CLUSTER BY a, a, b, c, d, e AS SELECT 1 AS a, 1 AS b, \
         1 AS c, 1 AS d, b'x' AS e",
    ] {
        assert_eq!(
            err(sql).message(),
            "Same column cannot be used multiple times as clustering column: 'a'",
            "for `{sql}`"
        );
    }
}

#[test]
fn a_non_column_cluster_by_entry_is_the_shape_passs_first_per_entry_test() {
    const SENTENCE: &str = "Entries in the CLUSTER BY clause must be column names";
    for sql in [
        "CREATE TABLE sq_scratch.b_cl_probe (a INT64, s STRUCT<q INT64>) CLUSTER BY s.q",
        "CREATE TABLE sq_scratch.b_cl_probe (a STRING, b INT64) CLUSTER BY LOWER(a)",
        "CREATE TABLE sq_scratch.b_cl_probe (a INT64, b INT64) CLUSTER BY a + 1",
        "CREATE TABLE sq_scratch.b_cl_probe (a INT64, b INT64) CLUSTER BY IF(a > 1, a, 1)",
        "CREATE TABLE sq_scratch.b_cl_probe (a INT64, b INT64) CLUSTER BY CAST(a AS STRING)",
        "CREATE TABLE sq_scratch.b_cl_probe (a INT64, b INT64) CLUSTER BY (a, b)",
        "CREATE TABLE sq_scratch.b_cl_probe (a INT64, b INT64) CLUSTER BY STRUCT(a AS q)",
        "CREATE TABLE sq_scratch.b_cl_probe (a INT64, b INT64) CLUSTER BY (SELECT 1)",
    ] {
        let error = err(sql);
        assert_eq!(error.message(), SENTENCE, "for `{sql}`");
        assert_eq!(
            error.analysis_kind(),
            Some(AnalysisKind::ProductRestriction),
            "for `{sql}`"
        );
        assert_eq!(error.span(), None, "for `{sql}`");
    }
    for sql in [
        "CREATE TABLE sq_scratch.b_cl_probe (a INT64, s STRUCT<q INTERVAL>) CLUSTER BY s.q",
        "CREATE TABLE sq_scratch.b_cl_probe (a STRING, b INT64) CLUSTER BY CAST(a AS BYTES)",
    ] {
        assert_eq!(err(sql).message(), SENTENCE, "for `{sql}`");
    }
    #[rustfmt::skip]
    assert_messages(&[
        (
            "CREATE TABLE sq_scratch.b_cl_probe (a INTERVAL, s STRUCT<q INT64>) CLUSTER BY a, s.q",
            "Use of INTERVAL type as a CLUSTER BY column is not supported",
        ),
        (
            "CREATE TABLE sq_scratch.b_cl_probe (a INTERVAL, s STRUCT<q INT64>) CLUSTER BY s.q, a",
            SENTENCE,
        ),
        (
            "CREATE TABLE sq_scratch.b_cl_probe (a ARRAY<INT64>, s STRUCT<q INT64>) CLUSTER BY \
             s.q, a",
            SENTENCE,
        ),
        (
            "CREATE TABLE sq_scratch.b_cl_probe (a STRUCT<z INT64>, b INT64) CLUSTER BY a, b + 1",
            "CLUSTER BY columns may only have simple types, but column a has type STRUCT<z INT64>",
        ),
        (
            "CREATE TABLE sq_scratch.b_cl_probe (a INT64, b INT64, c INT64, d INT64, e INTERVAL, \
             s STRUCT<q INT64>) CLUSTER BY a, b, c, d, e, s.q",
            "Use of INTERVAL type as a CLUSTER BY column is not supported",
        ),
        (
            "CREATE TABLE sq_scratch.b_cl_probe (a INT64, b INT64, c INT64, d INT64, e INTERVAL, \
             s STRUCT<q INT64>) CLUSTER BY a, b, c, d, s.q, e",
            SENTENCE,
        ),
        ("CREATE TABLE sq_scratch.b_cl_probe (a INT64, b INT64) CLUSTER BY a, a + 1", SENTENCE),
        (
            "CREATE TABLE sq_scratch.b_cl_probe (a BYTES, s STRUCT<q INT64>) CLUSTER BY a, s.q",
            SENTENCE,
        ),
    ]);
    for sql in [
        "CREATE TABLE sq_scratch.b_cl_probe (a INT64, b INT64) CLUSTER BY (a)",
        "CREATE TABLE sq_scratch.b_cl_probe (a INT64, b INT64) CLUSTER BY CAST(a AS INT64)",
        "CREATE TABLE sq_scratch.b_cl_probe (a INT64, b INT64) CLUSTER BY SAFE_CAST(a AS INT64)",
        "CREATE TABLE sq_scratch.b_cl_probe (a INT64, b INT64) CLUSTER BY CAST(CAST(a AS INT64) \
         AS INT64)",
        "CREATE TABLE sq_scratch.b_cl_probe (a STRING, b INT64) CLUSTER BY CAST(a AS STRING)",
    ] {
        assert!(
            analyze(sql, &catalog()).is_ok(),
            "the tree carries no cast or paren, so this resolves: `{sql}`"
        );
    }
    assert_messages(&[
        (
            "CREATE TABLE sq_scratch.b_cl_probe (a INTERVAL, b INT64) CLUSTER BY CAST(a AS \
             INTERVAL)",
            "Use of INTERVAL type as a CLUSTER BY column is not supported",
        ),
        (
            "CREATE TABLE sq_scratch.b_cl_probe (a ARRAY<INT64>, b INT64) CLUSTER BY CAST(a AS \
             ARRAY<INT64>)",
            "CLUSTER BY columns may only have simple types, but column a has type ARRAY<INT64>",
        ),
        (
            "CREATE TABLE sq_scratch.b_cl_probe (a BYTES, b INT64) CLUSTER BY CAST(a AS BYTES)",
            "Field a has type BYTES, which is not supported for clustering.",
        ),
        (
            "CREATE TABLE sq_scratch.b_cl_probe (a INT64, b INT64) CLUSTER BY CAST(a AS NUMERIC)",
            SENTENCE,
        ),
        (
            "CREATE TABLE sq_scratch.b_cl_probe (a STRING, b INT64) CLUSTER BY CAST(a AS INT64)",
            SENTENCE,
        ),
        (
            "CREATE TABLE sq_scratch.b_cl_probe (a INT64, b INT64) CLUSTER BY SAFE_CAST(a AS \
             STRING)",
            SENTENCE,
        ),
        (
            "CREATE TABLE sq_scratch.b_cl_probe (s STRUCT<q INT64>, b INT64) CLUSTER BY (s).q",
            SENTENCE,
        ),
    ]);
    for sql in [
        "CREATE TABLE sq_scratch.b_cl_probe (a INT64, s STRUCT<q INT64>) CLUSTER BY s.q \
         OPTIONS(description='x', description='y')",
        "CREATE TABLE sq_scratch.b_cl_probe (a INT64 OPTIONS(kms_key_name='x'), s STRUCT<q \
         INT64>) CLUSTER BY s.q",
        "CREATE TABLE sq_scratch.b_cl_probe (a INT64, s STRUCT<q INT64>, PRIMARY KEY(a) NOT \
         ENFORCED OPTIONS(description='x')) CLUSTER BY s.q",
        "CREATE TABLE sq_scratch.b_cl_probe CLUSTER BY s.q OPTIONS(description='x', \
         description='y') AS SELECT 1 AS a, STRUCT(1 AS q) AS s",
        "CREATE TABLE sq_scratch.b_cl_probe (a INT64, s STRUCT<q INT64>, PRIMARY KEY (a)) CLUSTER \
         BY s.q",
        "CREATE TABLE sq_scratch.b_cl_probe (a INT64, s STRUCT<q INT64>, FOREIGN KEY (a) \
         REFERENCES KeyValue(Key)) CLUSTER BY s.q",
        "CREATE TABLE sq_scratch.b_cl_probe CLUSTER BY s.q AS SELECT STRUCT(1 AS q) AS s, \
         BIT_AND(DISTINCT n) OVER () AS y FROM UNNEST([1,2]) AS n",
        "CREATE TABLE sq_scratch.b_cl_probe (a INT64, s STRUCT<q INT64>, FOREIGN KEY (a) \
         REFERENCES KeyValue(Key) NOT ENFORCED) CLUSTER BY s.q",
        "CREATE TABLE sq_scratch.b_cl_probe (a INT64, s STRUCT<q INT64>) CLUSTER BY s.q, s.q, \
         s.q, s.q, s.q",
    ] {
        assert_eq!(err(sql).message(), SENTENCE, "for `{sql}`");
    }
    for sql in [
        "CREATE OR REPLACE TABLE sq_scratch.b_cl_probe (a INT64, s STRUCT<q INT64>) CLUSTER BY s.q",
        "CREATE TABLE sq_scratch.b_cl_probe CLUSTER BY s.q AS SELECT 1 AS a, STRUCT(1 AS q) AS s",
        "CREATE TABLE sq_scratch.b_cl_probe (a INT64, b INT64, s STRUCT<q INT64>) CLUSTER BY s.q \
         AS SELECT 1 AS a, 1 AS b, STRUCT(1 AS q) AS s",
        "CREATE TABLE sq_scratch.b_cl_probe CLUSTER BY b + 1 AS SELECT 1 AS a, 1 AS b",
    ] {
        assert_eq!(err(sql).message(), SENTENCE, "for `{sql}`");
    }
    assert_eq!(
        analyze(
            "CREATE TEMP TABLE b_cl_probe (a INT64, s STRUCT<q INT64>) CLUSTER BY s.q",
            &catalog()
        )
        .unwrap_err()
        .message(),
        A_LONE_TEMPORARY_TABLE_WANTS_A_SCRIPT,
        "real_bigquery answered this dry run so",
    );
    assert_service_replies(&[
        (
            "CREATE TABLE sq_scratch.b_cl_probe (a INT64, b INT64) CLUSTER BY 1",
            "CLUSTER BY expression must not be constant at [1:66]",
        ),
        (
            "CREATE TABLE sq_scratch.b_cl_probe (a INT64, b INT64) CLUSTER BY SUM(a)",
            "Aggregate function SUM not allowed in CLUSTER BY at [1:66]",
        ),
        (
            "CREATE TABLE sq_scratch.b_cl_probe (a INT64, b INT64) CLUSTER BY COUNT(*)",
            "Aggregate function COUNT(*) not allowed in CLUSTER BY at [1:66]",
        ),
        (
            "CREATE TABLE sq_scratch.b_cl_probe (a INT64, b INT64) CLUSTER BY ROW_NUMBER() OVER ()",
            "Analytic function not allowed in CLUSTER BY at [1:66]",
        ),
        (
            "CREATE TABLE sq_scratch.b_cl_probe (a JSON, b INT64) CLUSTER BY a.q",
            "CLUSTER BY expression must be groupable, but type is JSON at [1:65]",
        ),
        (
            "CREATE TABLE sq_scratch.b_cl_probe (a INT64, s STRUCT<q INT64>) CLUSTER BY s.zz",
            "Field name zz does not exist in STRUCT<q INT64> at [1:78]",
        ),
        (
            "CREATE TABLE sq_scratch.b_cl_probe (a INT64, b INT64) CLUSTER BY zz + 1",
            "Unrecognized name: zz at [1:66]",
        ),
        (
            "CREATE TABLE sq_scratch.b_cl_probe (a INT64, b INT64) CLUSTER BY CAST(a AS FLOAT64)",
            "CLUSTER BY expression may not be a floating point type at [1:66]",
        ),
        (
            "CREATE TABLE sq_scratch.b_cl_probe (a INT64, s STRUCT<q INT64>) CLUSTER BY s.q \
             OPTIONS(zzz_nope=1)",
            "Unknown option: zzz_nope at [1:88]",
        ),
    ]);
}

fn in_a_script() -> AnalyzeOptions {
    AnalyzeOptions::default().with_temporary_table_holder(TemporaryTableHolder::ScriptOrSession)
}

const A_LONE_TEMPORARY_TABLE_WANTS_A_SCRIPT: &str =
    "Use of CREATE TEMPORARY TABLE requires a script or session";

#[test]
fn a_temporary_table_meets_the_pass_only_inside_a_script() {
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
    for (columns, tail) in per_rule {
        let control = format!("CREATE TABLE t1 {columns} {tail}");
        let temporary = format!("CREATE TEMP TABLE t1 {columns} {tail}");
        assert!(
            analyze(&control, &catalog()).is_err(),
            "this pass must refuse the non-temporary spelling, or the row below \
             proves nothing: `{control}`"
        );
        assert_eq!(
            analyze(&temporary, &catalog()).unwrap_err().message(),
            A_LONE_TEMPORARY_TABLE_WANTS_A_SCRIPT,
            "a lone TEMP table is refused ahead of this pass; real_bigquery answered so for \
             `CREATE TEMP TABLE b_cl_probe {columns} {tail}` wherever that shape was asked"
        );
        assert!(
            analyze_with(&temporary, &catalog(), &in_a_script()).is_err(),
            "assumed: a script's CREATE TEMP TABLE meets the pass CREATE TABLE does: `{temporary}`"
        );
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
        assert!(
            analyze(control, &catalog()).is_err(),
            "control should be refused: `{control}`"
        );
        assert_eq!(
            analyze(temporary, &catalog()).unwrap_err().message(),
            A_LONE_TEMPORARY_TABLE_WANTS_A_SCRIPT,
            "`{temporary}`"
        );
        assert!(
            analyze_with(temporary, &catalog(), &in_a_script()).is_err(),
            "assumed: a script's CREATE TEMP TABLE meets the pass CREATE TABLE does: `{temporary}`"
        );
    }
    assert_eq!(
        analyze_with(
            "CREATE TEMP TABLE t1 (a INT64, b INT64) CLUSTER BY a, a",
            &catalog(),
            &in_a_script()
        )
        .unwrap_err()
        .message(),
        "Field can only appear once in clustering fields. Invalid field: a.",
        "real_bigquery ran it as a script on 2026-09-23",
    );
    for (sql, sentence) in [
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
    ] {
        assert_eq!(
            analyze_with(sql, &catalog(), &in_a_script())
                .unwrap_err()
                .message(),
            sentence,
            "real_bigquery ran `{sql}; SELECT 1` as a script on 2026-09-23",
        );
    }
    assert!(
        analyze(
            "CREATE TEMP VIEW sq_scratch.zz_x22_tv OPTIONS(description='x', description='y') \
             AS SELECT 1 AS a",
            &catalog()
        )
        .is_ok(),
        "a temporary view reaches no rule of the pass"
    );
    assert_replies_with(
        &catalog(),
        &in_a_script(),
        &[
            (
                "CREATE TEMP TABLE t1 (a INT64, a INT64)",
                "ERROR: Duplicate column name a in CREATE TABLE [at 1:32]",
            ),
            (
                "CREATE TEMP TABLE t1 (a INT64, b INT64) CLUSTER BY 1",
                "ERROR: CLUSTER BY expression must not be constant [at 1:52]",
            ),
            (
                "CREATE TEMP TABLE t1 (a INT64, s STRUCT<q INT64>) CLUSTER BY s.zz",
                "ERROR: Field name zz does not exist in STRUCT<q INT64> [at 1:64]",
            ),
        ],
        Error::upstream_string,
    );
    assert_eq!(
        err(
            "CREATE VIEW sq_scratch.zz_x22_v OPTIONS(description='x', description='y') \
             AS SELECT 1 AS a"
        )
        .message(),
        "'description' is specified more than once in table OPTIONS",
        "the temporary spelling of this statement answers `CREATE TEMP VIEW is unsupported` \
         at the service (dry run 2026-07-31 on the qualified name); the temporary form \
         passes frontend analysis so the engine can report that refusal",
    );
}

#[test]
fn a_materialized_views_definition_rules_precede_its_clustering_rules() {
    const REPEAT: &str = "Field can only appear once in clustering fields. Invalid field: name.";
    const SORT: &str = "Incremental materialized views do not support the Sort operation.";
    // Each SQL and reply was a live dry run on 2026-12-05.
    assert_unpositioned_messages(&[
        (
            "CREATE MATERIALIZED VIEW sq_scratch.zz_mvc CLUSTER BY name, name AS SELECT name, \
             COUNT(*) AS n FROM sq_scratch.gt_person GROUP BY name",
            REPEAT,
        ),
        (
            "CREATE MATERIALIZED VIEW sq_scratch.zz_mvc CLUSTER BY name, NAME AS SELECT name, \
             COUNT(*) AS n FROM sq_scratch.gt_person GROUP BY name",
            REPEAT,
        ),
        (
            "CREATE MATERIALIZED VIEW sq_scratch.zz_mvc CLUSTER BY name, name AS SELECT name, \
             COUNT(*) AS n FROM sq_scratch.gt_person GROUP BY name ORDER BY name",
            SORT,
        ),
        (
            "CREATE MATERIALIZED VIEW sq_scratch.zz_mvc CLUSTER BY name, name AS SELECT name, id \
             FROM sq_scratch.gt_person LIMIT 5",
            "Incremental materialized views do not support the Limit operation.",
        ),
        (
            "CREATE MATERIALIZED VIEW sq_scratch.zz_mvc CLUSTER BY name, name AS SELECT name, \
             COUNT(*) AS `_file_n` FROM sq_scratch.gt_person GROUP BY name",
            "Invalid field name \"_file_n\". Field names are not allowed to start with the \
             (case-insensitive) prefixes _PARTITION, _TABLE_, _FILE_, _ROW_TIMESTAMP, __ROOT__, \
             _COLIDENTIFIER, and __DREMEL_PK_MERGED_STRUCT_",
        ),
        (
            "CREATE MATERIALIZED VIEW sq_scratch.zz_mvc CLUSTER BY name, id, a, b, c AS SELECT \
             name, id, id + 1 AS a, id + 2 AS b, id + 3 AS c FROM sq_scratch.gt_person ORDER BY 1",
            SORT,
        ),
        (
            "CREATE MATERIALIZED VIEW sq_scratch.zz_mvc CLUSTER BY name, id, a, b, name AS SELECT \
             name, id, id + 1 AS a, id + 2 AS b FROM sq_scratch.gt_person",
            "5 clustering fields specified, exceeding the limit of 4.",
        ),
        (
            "CREATE MATERIALIZED VIEW sq_scratch.zz_mvc CLUSTER BY b AS SELECT CAST(name AS \
             BYTES) AS b, COUNT(*) AS n FROM sq_scratch.gt_person GROUP BY 1 ORDER BY 1",
            SORT,
        ),
        (
            "CREATE MATERIALIZED VIEW sq_scratch.zz_mvc CLUSTER BY b AS SELECT CAST(name AS \
             BYTES) AS b, COUNT(*) AS n FROM sq_scratch.gt_person GROUP BY 1",
            "Field b has type BYTES, which is not supported for clustering.",
        ),
        (
            "CREATE MATERIALIZED VIEW sq_scratch.zz_mvc CLUSTER BY name, name AS SELECT name, \
             RAND() AS r FROM sq_scratch.gt_person",
            "Non-deterministic functions are not supported in incremental materialized views.",
        ),
    ]);
}

#[test]
fn the_cluster_by_field_count_limit_is_four_written_entries() {
    assert_product_restrictions(&[
        (
            "CREATE TABLE sq_scratch.b_cl_probe (a INT64, b INT64, c INT64, d INT64, e INT64) \
             CLUSTER BY a, b, c, d, e",
            "5 clustering fields specified, exceeding the limit of 4.",
        ),
        (
            "CREATE TABLE sq_scratch.b_cl_probe (a INT64, b INT64, c INT64, d INT64, e INT64, f \
             INT64) CLUSTER BY a, b, c, d, e, f",
            "6 clustering fields specified, exceeding the limit of 4.",
        ),
        (
            "CREATE TABLE sq_scratch.b_cl_probe (a INT64, b INT64, c INT64, d INT64, e INT64) \
             CLUSTER BY a, b, c, d, `e`",
            "5 clustering fields specified, exceeding the limit of 4.",
        ),
        (
            "CREATE TABLE sq_scratch.b_cl_probe (a BYTES, b INT64, c INT64, d INT64, e INT64) \
             CLUSTER BY a, b, c, d, e",
            "5 clustering fields specified, exceeding the limit of 4.",
        ),
        (
            "CREATE TABLE sq_scratch.b_cl_probe CLUSTER BY a, b, c, d, e AS SELECT 1 AS a, 1 AS \
             b, 1 AS c, 1 AS d, 1 AS e",
            "5 clustering fields specified, exceeding the limit of 4.",
        ),
        (
            "CREATE TABLE sq_scratch.b_cl_probe CLUSTER BY a, b, c, d, e, f AS SELECT 1 AS a, 1 \
             AS b, 1 AS c, 1 AS d, 1 AS e, 1 AS f",
            "6 clustering fields specified, exceeding the limit of 4.",
        ),
        (
            "CREATE TABLE sq_scratch.b_cl_probe CLUSTER BY a, b, c, d, e AS SELECT 1 AS a, 1 AS \
             b, 1 AS c, 1 AS d, b'x' AS e",
            "5 clustering fields specified, exceeding the limit of 4.",
        ),
        (
            "CREATE TABLE sq_scratch.b_cl_probe (a INT64, b INT64, c INT64, d INT64, e INT64) \
             CLUSTER BY a, b, c, d, a",
            "5 clustering fields specified, exceeding the limit of 4.",
        ),
    ]);
    for sql in [
        "CREATE TABLE sq_scratch.b_cl_probe (a INT64, b INT64, c INT64, d INT64) CLUSTER BY a, b, \
         c, d",
        "CREATE TABLE sq_scratch.b_cl_probe CLUSTER BY a, b, c, d AS SELECT 1 AS a, 1 AS b, 1 AS \
         c, 1 AS d",
    ] {
        assert!(
            analyze(sql, &catalog()).is_ok(),
            "four entries should resolve: `{sql}`"
        );
    }
    assert_unpositioned_messages(&[
        (
            "CREATE TABLE sq_scratch.b_cl_probe (a INT64, b INT64, c INT64, d INT64, e INT64) \
             CLUSTER BY a, b, c, d, e OPTIONS(description='x', description='y')",
            "'description' is specified more than once in table OPTIONS",
        ),
        (
            "CREATE TABLE sq_scratch.b_cl_probe (a INT64, b INT64, c INT64, d INT64, e INT64) \
             CLUSTER BY a, b, c, d, e OPTIONS(use_longest_match=true)",
            "Unsupported option 'use_longest_match' in table OPTIONS",
        ),
        (
            "CREATE TABLE sq_scratch.b_cl_probe (a INT64, b INT64, c INT64, d INT64, e INT64 \
             OPTIONS(kms_key_name='x')) CLUSTER BY a, b, c, d, e",
            "Unsupported option 'kms_key_name' in OPTIONS for field e",
        ),
        (
            "CREATE TABLE sq_scratch.b_cl_probe (a INT64, b INT64, c INT64, d INT64, e INT64 \
             OPTIONS(description='x', description='y')) CLUSTER BY a, b, c, d, e",
            "'description' is specified more than once in OPTIONS for field e",
        ),
        (
            "CREATE TABLE sq_scratch.b_cl_probe (a INT64, b INT64, c INT64, d INT64, e INT64, \
             PRIMARY KEY(a) NOT ENFORCED OPTIONS(description='x')) CLUSTER BY a, b, c, d, e",
            "Primary key options are not supported",
        ),
        (
            "CREATE TABLE sq_scratch.b_cl_probe (a INT64, b INT64, c INT64, d INT64, e INT64, \
             FOREIGN KEY(a) REFERENCES KeyValue(Key) NOT ENFORCED OPTIONS(description='x')) \
             CLUSTER BY a, b, c, d, e",
            "Options are not supported for FOREIGN KEY",
        ),
        (
            "CREATE TABLE sq_scratch.b_cl_probe CLUSTER BY a, b, c, d, e \
             OPTIONS(description='x', description='y') AS SELECT 1 AS a, 1 AS b, 1 AS c, 1 AS d, \
             1 AS e",
            "'description' is specified more than once in table OPTIONS",
        ),
        (
            "CREATE TABLE sq_scratch.b_cl_probe CLUSTER BY a, b, c, d, e AS SELECT 1 AS a, 1 AS \
             b, 1 AS c, 1 AS d, 1 AS e, BIT_AND(DISTINCT n) OVER () AS y FROM UNNEST([1,2]) AS n",
            "Analytic function bit_and does not support DISTINCT.",
        ),
        (
            "CREATE TABLE sq_scratch.b_cl_probe CLUSTER BY a, b, c, d, e AS SELECT 1 AS a, 1 AS \
             b, 1 AS c, 1 AS d, [1] AS e",
            "CLUSTER BY columns may only have simple types, but column e has type ARRAY<INT64>",
        ),
    ]);
    let interval_error = err(
        "CREATE TABLE sq_scratch.b_cl_probe CLUSTER BY a, b, c, d, e AS SELECT 1 AS a, 1 AS b, \
         1 AS c, 1 AS d, INTERVAL 1 DAY AS e",
    );
    assert_eq!(
        interval_error.message(),
        "Use of INTERVAL type as a CLUSTER BY column is not supported"
    );
    assert_eq!(interval_error.span(), None);
    {
        let sql = "CREATE TABLE sq_scratch.b_cl_probe (a INT64, b INT64, c INT64, d INT64, s STRUCT<q \
         INT64>) CLUSTER BY a, b, c, d, s.q";
        assert_eq!(
            err(sql).message(),
            "Entries in the CLUSTER BY clause must be column names",
            "for `{sql}`"
        );
    }
    assert_resolves(&[
        "CREATE TABLE sq_scratch.b_cl_probe (a INT64, b INT64, c INT64, d INT64, e INT64, FOREIGN \
         KEY (a) REFERENCES KeyValue(Key) NOT ENFORCED) CLUSTER BY a, b, c, d, e",
        "CREATE TABLE sq_scratch.b_cl_probe (a INT64, b INT64, c INT64, d INT64, e INT64, FOREIGN \
         KEY (a) REFERENCES KeyValue(Key) NOT ENFORCED) CLUSTER BY a, b, c, d, e, a",
    ]);
    assert_eq!(
        err(
            "CREATE TABLE sq_scratch.b_cl_probe (a INT64, b INT64, c INT64, d INT64, e INT64, \
             FOREIGN KEY (a) REFERENCES KeyValue(Key) NOT ENFORCED OPTIONS(description='x')) \
             CLUSTER BY a, b, c, d, e"
        )
        .message(),
        "Options are not supported for FOREIGN KEY"
    );
    for sql in [
        "CREATE TABLE sq_scratch.b_cl_probe CLUSTER BY a, b, c, d, e, a AS SELECT 1 AS a, 1 AS b, \
         1 AS c, 1 AS d, 1 AS e",
        "CREATE TABLE sq_scratch.b_cl_probe (a INT64, b INT64, c INT64, d INT64, e INT64) CLUSTER \
         BY a, b, c, d, a AS SELECT 1 AS a, 1 AS b, 1 AS c, 1 AS d, 1 AS e",
    ] {
        assert_eq!(
            err(sql).message(),
            "Same column cannot be used multiple times as clustering column: 'a'",
            "for `{sql}`"
        );
    }
    assert_service_replies(&[
        (
            "CREATE TABLE sq_scratch.b_cl_probe (a INT64, b INT64, c INT64, d INT64, e FLOAT64) \
             CLUSTER BY a, b, c, d, e",
            "CLUSTER BY expression may not be a floating point type at [1:107]",
        ),
        (
            "CREATE TABLE sq_scratch.b_cl_probe (a INT64, b INT64, c INT64, d INT64, e JSON) \
             CLUSTER BY a, b, c, d, e",
            "CLUSTER BY expression must be groupable, but type is JSON at [1:104]",
        ),
        (
            "CREATE TABLE sq_scratch.b_cl_probe (a INT64, b INT64, c INT64, d INT64) CLUSTER BY \
             a, b, c, d, zz",
            "Unrecognized name: zz at [1:96]",
        ),
        (
            "CREATE TABLE sq_scratch.b_cl_probe (a INT64, b INT64, c INT64, d INT64, e INT64) \
             CLUSTER BY a, b, c, d, e OPTIONS(zzz_nope=1, zzz_nope=2)",
            "Unknown option: zzz_nope at [1:115]",
        ),
    ]);
}

#[test]
fn the_cluster_by_column_repeat_has_one_sentence_ahead_of_the_field_count() {
    const SCHEMA_A: &str = "Field can only appear once in clustering fields. Invalid field: a.";
    const QUERY_A: &str = "Same column cannot be used multiple times as clustering column: 'a'";
    #[rustfmt::skip]
    assert_product_restrictions(&[
        ("CREATE TABLE sq_scratch.b_cl_probe CLUSTER BY a, a AS SELECT 1 AS a, 1 AS b", QUERY_A),
        (
            "CREATE TABLE sq_scratch.b_cl_probe (a INT64, b INT64) CLUSTER BY a, a AS SELECT 1 AS \
             a, 1 AS b",
            QUERY_A,
        ),
        (
            "CREATE TABLE sq_scratch.b_cl_probe (a INT64, b INT64, c INT64) CLUSTER BY a, b, a AS \
             SELECT 1 AS a, 1 AS b, 1 AS c",
            QUERY_A,
        ),
        (
            "CREATE TABLE sq_scratch.b_cl_probe CLUSTER BY a, b, b, a AS SELECT 1 AS a, 1 AS b",
            "Same column cannot be used multiple times as clustering column: 'b'",
        ),
        (
            "CREATE TABLE sq_scratch.b_cl_probe CLUSTER BY a, b, c, b AS SELECT 1 AS a, 1 AS b, 1 \
             AS c",
            "Same column cannot be used multiple times as clustering column: 'b'",
        ),
        (
            "CREATE TABLE sq_scratch.b_cl_probe CLUSTER BY `A`, `a` AS SELECT 1 AS a, 1 AS b",
            QUERY_A,
        ),
        (
            "CREATE TABLE sq_scratch.b_cl_probe CLUSTER BY a, a AS SELECT 1 AS A, 1 AS b",
            "Same column cannot be used multiple times as clustering column: 'A'",
        ),
        (
            "CREATE TABLE sq_scratch.b_cl_probe (A INT64, b INT64) CLUSTER BY a, a AS SELECT 1 AS \
             a, 1 AS b",
            "Same column cannot be used multiple times as clustering column: 'A'",
        ),
        (
            "CREATE TABLE sq_scratch.b_cl_probe (a INT64, b INT64) CLUSTER BY a, a AS SELECT 1 AS \
             A, 1 AS b",
            QUERY_A,
        ),
        (
            "CREATE TABLE sq_scratch.b_cl_probe CLUSTER BY `a b`, `a b` AS SELECT 1 AS `a b`, 1 \
             AS c",
            "Same column cannot be used multiple times as clustering column: 'a b'",
        ),
        (
            "CREATE TABLE sq_scratch.b_cl_probe CLUSTER BY `Ô`, `Ô` AS SELECT 1 AS `Ô`, 1 AS b",
            "Same column cannot be used multiple times as clustering column: 'Ô'",
        ),
        (
            "CREATE TABLE sq_scratch.b_cl_probe CLUSTER BY a, a AS SELECT 1 AS a, 1 AS b UNION \
             ALL SELECT 2, 2",
            QUERY_A,
        ),
        (
            "CREATE OR REPLACE TABLE sq_scratch.b_cl_probe CLUSTER BY a, a AS SELECT 1 AS a, 1 AS \
             b",
            QUERY_A,
        ),
        ("CREATE TABLE sq_scratch.b_cl_probe CLUSTER BY a, a AS SELECT b'x' AS a, 1 AS b", QUERY_A),
        (
            "CREATE TABLE sq_scratch.b_cl_probe CLUSTER BY b, b, a AS SELECT b'x' AS a, 1 AS b",
            "Same column cannot be used multiple times as clustering column: 'b'",
        ),
        (
            "CREATE TABLE sq_scratch.b_cl_probe (a ARRAY<INT64>, b INT64) CLUSTER BY a, a",
            "CLUSTER BY columns may only have simple types, but column a has type ARRAY<INT64>",
        ),
        (
            "CREATE TABLE sq_scratch.b_cl_probe (a ARRAY<INT64>, b INT64) CLUSTER BY b, b, a",
            "CLUSTER BY columns may only have simple types, but column a has type ARRAY<INT64>",
        ),
        (
            "CREATE TABLE sq_scratch.b_cl_probe (a INTERVAL, b INT64) CLUSTER BY b, b, a",
            "Use of INTERVAL type as a CLUSTER BY column is not supported",
        ),
        (
            "CREATE TABLE sq_scratch.b_cl_probe CLUSTER BY b, b, a AS SELECT [1] AS a, 1 AS b",
            "CLUSTER BY columns may only have simple types, but column a has type ARRAY<INT64>",
        ),
        (
            "CREATE TABLE sq_scratch.b_cl_probe (a INT64, b INT64) CLUSTER BY a, a \
             OPTIONS(description='x', description='y')",
            "'description' is specified more than once in table OPTIONS",
        ),
        (
            "CREATE TABLE sq_scratch.b_cl_probe (a INT64, b INT64) CLUSTER BY a, a \
             OPTIONS(use_longest_match=true)",
            "Unsupported option 'use_longest_match' in table OPTIONS",
        ),
        (
            "CREATE TABLE sq_scratch.b_cl_probe (a INT64 OPTIONS(kms_key_name='x'), b INT64) \
             CLUSTER BY a, a",
            "Unsupported option 'kms_key_name' in OPTIONS for field a",
        ),
        (
            "CREATE TABLE sq_scratch.b_cl_probe (a INT64, b INT64, PRIMARY KEY(b) NOT ENFORCED \
             OPTIONS(description='x')) CLUSTER BY a, a",
            "Primary key options are not supported",
        ),
        (
            "CREATE TABLE sq_scratch.b_cl_probe (a INT64, b INT64, FOREIGN KEY(b) REFERENCES \
             KeyValue(Key) NOT ENFORCED OPTIONS(description='x')) CLUSTER BY a, a",
            "Options are not supported for FOREIGN KEY",
        ),
        (
            "CREATE TABLE sq_scratch.b_cl_probe CLUSTER BY a, a OPTIONS(description='x', \
             description='y') AS SELECT 1 AS a, 1 AS b",
            "'description' is specified more than once in table OPTIONS",
        ),
        (
            "CREATE TABLE sq_scratch.b_cl_probe (a INT64, b INT64, PRIMARY KEY (b)) CLUSTER BY a, \
             a",
            "Enforcement of primary keys is not supported",
        ),
        (
            "CREATE TABLE sq_scratch.b_cl_probe (a INT64, b INT64, FOREIGN KEY (b) REFERENCES \
             KeyValue(Key)) CLUSTER BY a, a",
            "Enforcement of foreign keys is not supported yet",
        ),
        (
            "CREATE TABLE sq_scratch.b_cl_probe (a INT64, b INT64, PRIMARY KEY (a) NOT ENFORCED) \
             CLUSTER BY a, a AS SELECT 1 AS a, 1 AS b",
            QUERY_A,
        ),
        (
            "CREATE TABLE sq_scratch.b_cl_probe CLUSTER BY a, a AS SELECT 1 AS a, BIT_AND(DISTINCT \
             n) OVER () AS y FROM UNNEST([1,2]) AS n",
            "Analytic function bit_and does not support DISTINCT.",
        ),
        (
            "CREATE TABLE sq_scratch.b_cl_probe CLUSTER BY a, b, c, d, e, a AS SELECT 1 AS a, 1 \
             AS b, 1 AS c, 1 AS d, 1 AS e",
            QUERY_A,
        ),
    ]);
    assert_product_restrictions(&[
        (
            "CREATE TABLE sq_scratch.b_cl_probe (a INT64, b INT64) CLUSTER BY a, a",
            SCHEMA_A,
        ),
        (
            "CREATE TABLE sq_scratch.b_cl_probe (a INT64, b INT64) CLUSTER BY a, b, a, b",
            SCHEMA_A,
        ),
        (
            "CREATE TABLE sq_scratch.b_cl_probe (a INT64, b INT64) CLUSTER BY a, b, b, a",
            "Field can only appear once in clustering fields. Invalid field: b.",
        ),
        (
            "CREATE TABLE sq_scratch.b_cl_probe (a INT64, b INT64, c INT64) CLUSTER BY a, b, c, b",
            "Field can only appear once in clustering fields. Invalid field: b.",
        ),
        (
            "CREATE TABLE sq_scratch.b_cl_probe (a INT64, b INT64) CLUSTER BY a, A",
            SCHEMA_A,
        ),
        (
            "CREATE TABLE sq_scratch.b_cl_probe (a INT64, b INT64) CLUSTER BY `A`, `a`",
            SCHEMA_A,
        ),
        (
            "CREATE TABLE sq_scratch.b_cl_probe (A INT64, b INT64) CLUSTER BY a, a",
            "Field can only appear once in clustering fields. Invalid field: A.",
        ),
        (
            "CREATE TABLE sq_scratch.b_cl_probe (`a b` INT64, c INT64) CLUSTER BY `a b`, `a b`",
            "Field can only appear once in clustering fields. Invalid field: a b.",
        ),
        (
            "CREATE TABLE sq_scratch.b_cl_probe (`Ô` INT64, b INT64) CLUSTER BY `Ô`, `Ô`",
            "Field can only appear once in clustering fields. Invalid field: Ô.",
        ),
        (
            "CREATE OR REPLACE TABLE sq_scratch.b_cl_probe (a INT64, b INT64) CLUSTER BY a, a",
            SCHEMA_A,
        ),
        (
            "CREATE TABLE sq_scratch.b_cl_probe (a BYTES, b INT64) CLUSTER BY a, a",
            SCHEMA_A,
        ),
        (
            "CREATE TABLE sq_scratch.b_cl_probe (a BYTES, b INT64) CLUSTER BY b, b, a",
            "Field can only appear once in clustering fields. Invalid field: b.",
        ),
        (
            "CREATE TABLE sq_scratch.b_cl_probe (a INT64, b INT64) CLUSTER BY a, a \
             OPTIONS(description='x')",
            SCHEMA_A,
        ),
        (
            "CREATE TABLE sq_scratch.b_cl_probe (a INT64, b INT64, PRIMARY KEY (b) NOT ENFORCED) \
             CLUSTER BY a, a",
            SCHEMA_A,
        ),
        (
            "CREATE TABLE sq_scratch.b_cl_probe (a INT64, b INT64, c INT64, d INT64, e INT64) \
             CLUSTER BY a, a, b, c, d",
            "5 clustering fields specified, exceeding the limit of 4.",
        ),
        (
            "CREATE TABLE sq_scratch.b_cl_probe (a INT64, b INT64, PRIMARY KEY () NOT ENFORCED) \
             CLUSTER BY a, a",
            SCHEMA_A,
        ),
    ]);
    for sql in [
        "CREATE TABLE sq_scratch.b_cl_probe (a INT64, b INT64) CLUSTER BY a, b",
        "CREATE TABLE sq_scratch.b_cl_probe CLUSTER BY a, b AS SELECT 1 AS a, 1 AS b",
    ] {
        assert!(
            analyze(sql, &catalog()).is_ok(),
            "no repeat, should resolve: `{sql}`"
        );
    }
    for sql in [
        "CREATE TABLE sq_scratch.b_cl_probe (a INT64, s STRUCT<q INT64>) CLUSTER BY a, a, s.q",
        "CREATE TABLE sq_scratch.b_cl_probe (a INT64, s STRUCT<q INT64>) CLUSTER BY s.q, a, a",
        "CREATE TABLE sq_scratch.b_cl_probe (a INT64, b INT64) CLUSTER BY a, a, b + 1",
        "CREATE TABLE sq_scratch.b_cl_probe CLUSTER BY a, a, s.q AS SELECT 1 AS a, STRUCT(1 AS q) \
         AS s",
    ] {
        assert_eq!(
            err(sql).message(),
            "Entries in the CLUSTER BY clause must be column names",
            "for `{sql}`"
        );
    }
    assert_resolves(&[
        "CREATE TABLE sq_scratch.b_cl_probe (a INT64, b INT64, FOREIGN KEY (b) REFERENCES \
         KeyValue(Key) NOT ENFORCED) CLUSTER BY a, a",
        "CREATE TABLE sq_scratch.b_cl_probe (a INT64, b INT64, FOREIGN KEY (b) REFERENCES \
         KeyValue(Key) NOT ENFORCED) CLUSTER BY a, a AS SELECT 1 AS a, 1 AS b",
        "CREATE TABLE sq_scratch.b_cl_probe (a INT64 REFERENCES KeyValue(Key) NOT ENFORCED, b \
         INT64) CLUSTER BY b, b",
    ]);
    assert_service_replies(&[
        (
            "CREATE TABLE sq_scratch.b_cl_probe (a FLOAT64, b INT64) CLUSTER BY a, a",
            "CLUSTER BY expression may not be a floating point type at [1:68]",
        ),
        (
            "CREATE TABLE sq_scratch.b_cl_probe (a JSON, b INT64) CLUSTER BY a, a",
            "CLUSTER BY expression must be groupable, but type is JSON at [1:65]",
        ),
        (
            "CREATE TABLE sq_scratch.b_cl_probe (a INT64, b INT64) CLUSTER BY zz, zz",
            "Unrecognized name: zz at [1:66]",
        ),
        (
            "CREATE TABLE sq_scratch.b_cl_probe (a INT64, b INT64) CLUSTER BY a, a \
             OPTIONS(zzz_nope=1)",
            "Unknown option: zzz_nope at [1:79]",
        ),
        (
            "CREATE TABLE sq_scratch.b_cl_probe (`Ô` INT64, b INT64) CLUSTER BY `Ô`, `ô`",
            "Unrecognized name: `ô` at [1:73]",
        ),
    ]);
}

#[test]
fn the_cluster_by_passes_interleave_with_the_other_post_resolver_rules() {
    assert_product_restrictions(&[
        (
            "CREATE TABLE sq_scratch.opt_probe_zz (a BYTES) CLUSTER BY a \
             OPTIONS(description='x', description='y')",
            "'description' is specified more than once in table OPTIONS",
        ),
        (
            "CREATE TABLE sq_scratch.opt_probe_zz (a BYTES) CLUSTER BY a \
             OPTIONS(use_longest_match=true)",
            "Unsupported option 'use_longest_match' in table OPTIONS",
        ),
        (
            "CREATE TABLE sq_scratch.opt_probe_zz (a TIME OPTIONS(description='x', \
             description='y')) CLUSTER BY a",
            "'description' is specified more than once in OPTIONS for field a",
        ),
        (
            "CREATE TABLE sq_scratch.opt_probe_zz (a BYTES, b INT64, PRIMARY KEY(b) NOT ENFORCED \
             OPTIONS(description='x')) CLUSTER BY a",
            "Primary key options are not supported",
        ),
        (
            "CREATE TABLE sq_scratch.opt_probe_zz (a INTERVAL) CLUSTER BY a \
             OPTIONS(description='x', description='y')",
            "Use of INTERVAL type as a CLUSTER BY column is not supported",
        ),
        (
            "CREATE TABLE sq_scratch.opt_probe_zz (a ARRAY<INT64>) CLUSTER BY a \
             OPTIONS(description='x', description='y')",
            "CLUSTER BY columns may only have simple types, but column a has type ARRAY<INT64>",
        ),
        (
            "CREATE TABLE sq_scratch.opt_probe_zz (a ARRAY<INT64>, b INT64, PRIMARY KEY(b) NOT \
             ENFORCED OPTIONS(description='x')) CLUSTER BY a",
            "CLUSTER BY columns may only have simple types, but column a has type ARRAY<INT64>",
        ),
        (
            "CREATE TABLE sq_scratch.opt_probe_zz CLUSTER BY x AS SELECT b'a' AS x, \
             BIT_AND(DISTINCT n) OVER () AS y FROM UNNEST([1,2]) AS n",
            "Analytic function bit_and does not support DISTINCT.",
        ),
        (
            "CREATE TABLE sq_scratch.opt_probe_zz CLUSTER BY x AS SELECT [1,2] AS x, \
             BIT_AND(DISTINCT n) OVER () AS y FROM UNNEST([1,2]) AS n",
            "CLUSTER BY columns may only have simple types, but column x has type ARRAY<INT64>",
        ),
        (
            "CREATE TABLE sq_scratch.opt_probe_zz CLUSTER BY x OPTIONS(description='p', \
             description='q') AS SELECT BIT_AND(DISTINCT n) OVER () AS x FROM UNNEST([1,2]) AS n",
            "'description' is specified more than once in table OPTIONS",
        ),
    ]);
    assert_eq!(
        err("CREATE TABLE sq_scratch.opt_probe_zz (x BYTES) CLUSTER BY x OPTIONS(zzz_nope = 1)")
            .bigquery_string(),
        "Unknown option: zzz_nope at [1:69]",
    );
}
