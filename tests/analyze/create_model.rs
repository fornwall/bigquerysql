use super::{assert_divergences, assert_outcomes, assert_unsupported, rejected, resolved};

#[test]
fn create_model_refuses_upstreams_clause_combinations() {
    assert_outcomes(&[
        (
            "CREATE MODEL m REMOTE OPTIONS(model_type='linear_reg') AS (d AS (SELECT 1 a))",
            "The aliased query cannot be used with REMOTE at [1:60]",
        ),
        (
            "CREATE MODEL m INPUT (a INT64) OUTPUT (b BOOL) OPTIONS(model_type='linear_reg') AS SELECT 1 AS c",
            "The AS SELECT clause cannot be used with INPUT and OUTPUT at [1:84]",
        ),
        (
            "CREATE MODEL m INPUT (a INT64) OUTPUT (b BOOL) OPTIONS(model_type='linear_reg') AS (d AS (SELECT 1 a))",
            "The aliased query cannot be used with INPUT and OUTPUT at [1:85]",
        ),
        (
            "CREATE MODEL m WITH CONNECTION sq_scratch.conn OPTIONS(model_type='linear_reg') AS SELECT 1 AS c",
            "WITH CONNECTION clause can be specified only for remote models at [1:16]",
        ),
        (
            "CREATE MODEL m TRANSFORM (a) OPTIONS(model_type='linear_reg')",
            "The TRANSFORM clause cannot be used without AS SELECT clause at [1:16]",
        ),
        (
            "CREATE MODEL m TRANSFORM (a) OPTIONS(model_type='linear_reg') AS (d AS (SELECT 1 a))",
            "The TRANSFORM clause cannot be used with aliased query list at [1:16]",
        ),
        (
            "CREATE MODEL m OPTIONS(model_type='linear_reg') AS (d AS (SELECT 1 a), d AS (SELECT 2 b))",
            "Duplicate alias d for aliased query list at [1:72]",
        ),
        (
            "CREATE OR REPLACE MODEL IF NOT EXISTS m OPTIONS(model_type='linear_reg') AS SELECT 1 AS c",
            "CREATE MODEL cannot have both OR REPLACE and IF NOT EXISTS at [1:1]",
        ),
        (
            "CREATE PUBLIC MODEL m OPTIONS(model_type='linear_reg') AS SELECT 1 AS c",
            "CREATE MODEL with PUBLIC or PRIVATE modifiers is not supported at [1:1]",
        ),
        (
            "CREATE MODEL m OPTIONS(model_type='linear_reg') AS SELECT 1 AS c, 2 AS c",
            "CREATE MODEL has columns with duplicate name c at [1:52]",
        ),
        (
            "CREATE MODEL m OPTIONS(model_type='linear_reg') AS SELECT 1",
            "CREATE MODEL columns must be named, but column 1 has no name at [1:52]",
        ),
    ]);
    assert_unsupported(&[
        "CREATE MODEL m TRANSFORM (a) OPTIONS(model_type='linear_reg') AS SELECT 1 AS a",
    ]);
    assert!(
        resolved("CREATE MODEL m OPTIONS(model_type='linear_reg') AS SELECT 1 AS x")
            .starts_with("CreateModelStmt")
    );
}

#[test]
fn a_model_without_training_options_is_refused_after_its_lookups() {
    const EMPTY: &str = "training options cannot be empty";
    assert_outcomes(&[
        ("CREATE MODEL m AS SELECT 1 AS x", EMPTY),
        ("CREATE MODEL m", EMPTY),
        ("CREATE MODEL m OPTIONS()", EMPTY),
        (
            "CREATE OR REPLACE MODEL m OPTIONS() AS SELECT nosuchcol FROM t",
            EMPTY,
        ),
        ("@{a=1} CREATE MODEL m AS SELECT @nosuch_param AS x", EMPTY),
        ("CREATE MODEL m AS SELECT 1 AS c, 2 AS c", EMPTY),
        (
            "CREATE MODEL m INPUT (a INT64) OUTPUT (b BOOL) AS SELECT 1 AS c",
            EMPTY,
        ),
        ("CREATE MODEL m INPUT (a INT64) OUTPUT (b BOOL)", EMPTY),
        (
            "CREATE MODEL m WITH CONNECTION sq_scratch.conn AS SELECT 1 AS c",
            EMPTY,
        ),
        ("CREATE MODEL m REMOTE AS SELECT 1 AS c", EMPTY),
        ("CREATE MODEL m TRANSFORM (a)", EMPTY),
        ("CREATE MODEL m TRANSFORM (a) AS SELECT 1 AS a", EMPTY),
        (
            "CREATE MODEL m AS (training_data AS (SELECT x FROM t))",
            EMPTY,
        ),
        (
            "CREATE MODEL m AS (training_data AS (SELECT 1 AS x) WITH DEPTH)",
            EMPTY,
        ),
        (
            "CREATE MODEL m TRANSFORM (c, 1 AS d) AS SELECT 1 AS c",
            EMPTY,
        ),
        (
            "CREATE OR REPLACE MODEL IF NOT EXISTS m AS SELECT 1 AS x",
            EMPTY,
        ),
        ("CREATE PUBLIC MODEL m AS SELECT 1 AS x", EMPTY),
        (
            "CREATE MODEL m AS GRAPH g MATCH (a) RETURN a.nosuch AS x",
            EMPTY,
        ),
    ]);
    assert_outcomes(&[
        (
            "CREATE MODEL m AS (d AS (SELECT 1 a), d AS (SELECT 2 b))",
            "Duplicate alias d for aliased query list at [1:39]",
        ),
        (
            "CREATE OR REPLACE MODEL IF NOT EXISTS m AS (d AS (SELECT 1 a), d AS (SELECT 2 b))",
            "Duplicate alias d for aliased query list at [1:64]",
        ),
        (
            "CREATE MODEL m AS SELECT * FROM NoSuchTable",
            "Table not found: NoSuchTable at [1:33]",
        ),
        (
            "CREATE MODEL m OPTIONS() AS (a AS (SELECT 1 AS x), b AS (SELECT * FROM NoSuchTable))",
            "Table not found: NoSuchTable at [1:72]",
        ),
        (
            "CREATE MODEL m REMOTE WITH CONNECTION nosuch.conn",
            "Connection not found: nosuch.conn at [1:39]",
        ),
        (
            "CREATE MODEL m AS GRAPH nosuch MATCH (a) RETURN 1 AS x",
            "Not found: Property graph nosuch",
        ),
        (
            "CREATE MODEL m AS SELECT * FROM GRAPH_TABLE(nosuch MATCH (a) COLUMNS (1 AS x))",
            "Not found: Property graph nosuch",
        ),
    ]);
}

#[test]
fn a_transform_with_a_call_or_a_repeated_name_is_unsupported() {
    assert_unsupported(&[
        "CREATE MODEL m TRANSFORM (SUM(c) AS t) AS SELECT 1 AS c",
        "CREATE MODEL m TRANSFORM (SUM(c) OVER (ORDER BY c) AS t) AS SELECT 1 AS c",
        "CREATE MODEL m TRANSFORM (SUM(c) AS t) AS SELECT * FROM NoSuchTable",
        "CREATE MODEL m TRANSFORM (c a, 2 A) AS SELECT 1 AS c",
        "CREATE MODEL m TRANSFORM (c, c) AS SELECT 1 AS c",
        "CREATE OR REPLACE MODEL IF NOT EXISTS m TRANSFORM (SUM(c) AS t) AS SELECT 1 AS c",
    ]);
    // BigQuery refuses aggregate and analytic calls here and accepts scalar ones; no measured
    // rule tells them apart, so a scalar call gets the same refusal.
    let transform =
        rejected("CREATE MODEL m TRANSFORM (c) OPTIONS(model_type='linear_reg') AS SELECT 1 AS c")
            .bigquery_string();
    assert_divergences(&[(
        "CREATE MODEL sq_scratch.m TRANSFORM(CONCAT(a, 'x') AS t) AS SELECT 'a' AS a",
        &transform,
        "training options cannot be empty",
    )]);
}

#[test]
fn a_duplicate_aliased_query_is_refused_before_any_query_resolves() {
    // googlesql-frontend answers `Unrecognized name: nosuchcol` instead.
    assert_outcomes(&[(
        "CREATE OR REPLACE MODEL sq_scratch.m OPTIONS(model_type='linear_reg') \
         AS (a AS (SELECT nosuchcol), a AS (SELECT 1 AS x))",
        "Duplicate alias a for aliased query list at [1:100]",
    )]);
    // BigQuery resolves the modifier away; refusing it avoids dropping a clause silently.
    assert_divergences(&[(
        "CREATE MODEL m OPTIONS(model_type='linear_reg') AS (a AS (SELECT 1 AS x) WITH DEPTH)",
        "unsupported: an aliased query modifier on a `CREATE MODEL` query (upstream's \
         `ResolveCreateModelAliasedQueryList` resolves the query alone, and \
         `ResolvedCreateModelAliasedQuery` has no field the modifier could reach)",
        "Invalid query alias: a.",
    )]);
}
