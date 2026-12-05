use super::upstream;

#[test]
fn the_create_as_cast_wrapper_carries_no_collation_where_none_is_needed() {
    for (sql, output_column) in [
        (
            "CREATE TABLE t1 (x STRING COLLATE 'und:ci') AS SELECT 'a' AS x",
            "$create_as.x#2 AS x [STRING]",
        ),
        (
            "CREATE TABLE t1 (x STRING COLLATE 'und:ci', y FLOAT64) \
             AS SELECT COLLATE('a', 'und:ci') AS x, 1 AS y",
            "$create_as.x#3{Collation:\"und:ci\"} AS x [STRING]",
        ),
        (
            "CREATE TABLE t1 (x STRUCT<a STRING>, y FLOAT64) \
             AS SELECT STRUCT(COLLATE('a', 'und:ci') AS b) AS x, 1 AS y",
            "$create_as_cast.x#5 AS x [STRUCT<a STRING>]",
        ),
    ] {
        assert!(
            upstream(sql).contains(output_column),
            "upstream compares the declaration's *annotated* type against the query column's, so \
             the wrapper is entered on a type difference alone and then skips any column whose \
             annotations already agree (`CreateWrapperScanWithCasts`, resolver_query.cc:11956). \
             These three are the shapes where that leaves nothing for a collation-carrying Cast \
             to do: no wrapper at all, a column the wrapper skips, and a column whose cast drops \
             a collation the declaration does not ask for. All three are measured — \
             `googlesql-frontend` under `LANGUAGE_FEATURES_MAXIMUM` plus \
             FEATURE_COLLATION_SUPPORT on 2026-08-02, which the corpus comparison does not \
             enable and the reason this pin is not a case there — and real BigQuery accepts all three (dry run 2026-08-02 as \
             `sq_scratch.cac_ak`, `cac_bj` and `cac_bk`). `{sql}` should produce \
             `{output_column}`",
        );
    }
}
