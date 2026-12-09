use crate::support::{assert_parse_errors, assert_parses};
use bigquerysql::parse;

#[test]
fn alter_object_kinds_dump_their_own_node_name() {
    for (sql, node) in [
        ("ALTER TABLE foo SET OPTIONS()", "AlterTableStatement"),
        ("ALTER VIEW foo SET OPTIONS()", "AlterViewStatement"),
        (
            "ALTER MATERIALIZED VIEW foo SET OPTIONS()",
            "AlterMaterializedViewStatement",
        ),
        (
            "ALTER APPROX VIEW foo SET OPTIONS()",
            "AlterApproxViewStatement",
        ),
        ("ALTER SCHEMA foo SET OPTIONS()", "AlterSchemaStatement"),
        (
            "ALTER EXTERNAL SCHEMA foo SET OPTIONS()",
            "AlterExternalSchemaStatement",
        ),
        ("ALTER DATABASE foo SET OPTIONS()", "AlterDatabaseStatement"),
        (
            "ALTER CONNECTION foo SET OPTIONS()",
            "AlterConnectionStatement",
        ),
        ("ALTER MODEL foo SET OPTIONS()", "AlterModelStatement"),
        ("ALTER SEQUENCE foo SET OPTIONS()", "AlterSequenceStatement"),
    ] {
        let dumped = crate::support::dump(sql);
        let first = dumped.lines().next().unwrap_or_default();
        assert!(
            first.starts_with(node),
            "`{sql}` should dump as `{node}`, got `{first}`"
        );
    }
}

#[test]
fn the_word_before_index_is_what_bigquery_splits_on_and_only_the_plain_spelling_is_refused() {
    for (sql, bigquery_reply, refused_by_bigquery) in [
        (
            "ALTER INDEX i1 ON sq_scratch.pk_t SET OPTIONS (description = 'x')",
            "ALTER INDEX is not supported at [1:7]",
            true,
        ),
        (
            "ALTER SEARCH INDEX i1 ON sq_scratch.pk_t SET OPTIONS (description = 'x')",
            "Cannot alter search index on table pk_t because there is no BACKGROUND reservation.",
            false,
        ),
        (
            "ALTER VECTOR INDEX i1 ON sq_scratch.pk_t SET OPTIONS (description = 'x')",
            "unsupported option description",
            false,
        ),
        (
            "ALTER AI INDEX i1 ON sq_scratch.pk_t SET OPTIONS (description = 'x')",
            "Unsupported index type in ALTER INDEX statement: 3",
            false,
        ),
    ] {
        assert_eq!(
            parse(sql).is_err(),
            refused_by_bigquery,
            "a dry run on bigquerytest-503519 answered `{bigquery_reply}` for `{sql}` on \
             2026-08-07, so the split is BigQuery's grammar and not this port's accident. Only \
             the plain spelling is a parse-time refusal; the AI one is unpositioned, is BigQuery's \
             post-resolver validator rather than a resolver gate, and is not modelled here"
        );
    }
}

#[test]
fn alter_forms_real_googlesql_also_rejects() {
    assert_parse_errors(&[
        ("ALTER ;", "Syntax error: Unexpected \";\" at [1:7]"),
        (
            "ALTER TABLE",
            "Syntax error: Unexpected end of statement at [1:12]",
        ),
        (
            "ALTER TABLE foo",
            "Syntax error: Unexpected end of statement at [1:16]",
        ),
        (
            "ALTER TABLE foo ON bar SET OPTIONS()",
            "Syntax error: Unexpected keyword ON at [1:17]",
        ),
    ]);
}

#[test]
fn alter_index_carries_its_name_the_optional_on_table_and_the_action_list() {
    assert_parses(&[
        "ALTER SEARCH INDEX i ON sq_scratch.t ADD COLUMN c INT64",
        "ALTER SEARCH INDEX i ON sq_scratch.t ADD COLUMN c",
        "ALTER SEARCH INDEX i ON sq_scratch.t DROP COLUMN c",
        "ALTER SEARCH INDEX i ON sq_scratch.t ALTER COLUMN c SET OPTIONS(a=1)",
        "ALTER SEARCH INDEX i ON sq_scratch.t RENAME TO j",
        "ALTER SEARCH INDEX i ON sq_scratch.t SET DEFAULT COLLATE 'und:ci'",
        "ALTER SEARCH INDEX i ON sq_scratch.t DROP CONSTRAINT c",
        "ALTER SEARCH INDEX i ON sq_scratch.t REBUILD, SET OPTIONS(a=1)",
        "ALTER SEARCH INDEX i ON sq_scratch.t SET AS JSON '{}'",
        "ALTER VECTOR INDEX a.b.i ON c.d REBUILD, REBUILD",
        "ALTER search index if exists i on t rebuild",
    ]);
    assert_parse_errors(&[(
        "ALTER SEARCH INDEX i ON sq_scratch.t SET AS (SELECT 1)",
        "Syntax error: Expected keyword JSON or string literal but got \"(\" at [1:45]",
    )]);
}
