use super::{
    ACCEPTED_OUTRIGHT, assert_diverging_replies, assert_resolves, assert_service_replies,
    assert_unsupported, resolved,
};

#[test]
fn only_a_vector_index_reads_its_options_before_its_table() {
    assert_service_replies(&[
        (
            "CREATE SEARCH INDEX i ON no_such_table(Value) OPTIONS(zz_not_an_option = 1)",
            "Table not found: no_such_table at [1:26]",
        ),
        (
            "ALTER SEARCH INDEX i ON no_such_table SET OPTIONS(zz_not_an_option = 1)",
            "Table not found: no_such_table at [1:25]",
        ),
        (
            "CREATE VECTOR INDEX i ON no_such_table(arr) OPTIONS(zz_not_an_option = 1)",
            "unsupported option zz_not_an_option",
        ),
        (
            "ALTER VECTOR INDEX i ON no_such_table SET OPTIONS(zz_not_an_option = 1)",
            "unsupported option zz_not_an_option",
        ),
        (
            "ALTER VECTOR INDEX i ON sq_scratch.t SET OPTIONS(a=1)",
            "unsupported option a",
        ),
    ]);
    assert_diverging_replies(&[(
        "CREATE SEARCH INDEX zz_si ON sq_scratch.zz_no_such_table(c_string) \
             OPTIONS(zz_not_an_option = 1)",
        "Table not found: sq_scratch.zz_no_such_table at [1:30]",
        "Not found: Table bigquerytest-503519:sq_scratch.zz_no_such_table was not found in \
             location US",
    )]);
}

#[test]
fn the_two_index_kinds_word_option_refusals_differently() {
    assert_service_replies(&[
        (
            "CREATE SEARCH INDEX i ON KeyValue(Value) OPTIONS(zz_not_an_option = 1)",
            "Unknown option: zz_not_an_option at [1:50]",
        ),
        (
            "CREATE VECTOR INDEX i ON nested(arr) OPTIONS(zz_not_an_option = 1)",
            "unsupported option zz_not_an_option",
        ),
        (
            "CREATE SEARCH INDEX i ON KeyValue(Value) OPTIONS(analyzer = 1)",
            "Option analyzer value has type INT64 which cannot be coerced to expected type STRING \
             at [1:61]",
        ),
        (
            "CREATE VECTOR INDEX i ON nested(arr) OPTIONS(index_type = 1)",
            "Expected type STRING; found INT64; failed to set 'index_type' in OPTIONS() at [1:59]",
        ),
    ]);
}

#[test]
fn an_index_create_clause_refusal_starts_with_a_space() {
    assert_service_replies(&[
        (
            "CREATE OR REPLACE SEARCH INDEX i ON KeyValue(Value)",
            " OR REPLACE clause is not supported when creating search index at [1:1]",
        ),
        (
            "CREATE OR REPLACE SEARCH INDEX IF NOT EXISTS i ON KeyValue(Value)",
            " OR REPLACE clause is not supported when creating search index at [1:1]",
        ),
        (
            "CREATE SEARCH INDEX i ON KeyValue(Value) STORING(Key)",
            " STORING clause is not supported when creating search index at [1:1]",
        ),
        (
            "CREATE UNIQUE SEARCH INDEX i ON KeyValue(Value)",
            " UNIQUE is not supported when creating search index at [1:1]",
        ),
        (
            "CREATE UNIQUE VECTOR INDEX i ON nested(arr) OPTIONS(index_type = 'IVF')",
            " UNIQUE is not supported when creating vector index at [1:1]",
        ),
    ]);
}

#[test]
fn or_replace_is_refused_only_on_a_search_index() {
    assert!(
        resolved("CREATE OR REPLACE VECTOR INDEX i ON nested(arr) OPTIONS(index_type = 'IVF')")
            .starts_with("CreateIndexStmt i ON nested VECTOR CREATE_OR_REPLACE")
    );
    // The sentence names CREATE INDEX for a vector index too.
    assert_service_replies(&[(
        "CREATE OR REPLACE VECTOR INDEX IF NOT EXISTS i ON nested(arr) \
         OPTIONS(index_type = 'IVF')",
        "CREATE INDEX cannot have both OR REPLACE and IF NOT EXISTS at [1:1]",
    )]);
}

#[test]
fn a_missing_on_clause_outranks_every_other_index_rule() {
    assert_service_replies(&[
        (
            "DROP SEARCH INDEX a.b.i",
            "DROP SEARCH INDEX statement must have the ON <table> clause.",
        ),
        (
            "ALTER SEARCH INDEX i RENAME TO j",
            "ALTER SEARCH INDEX statement must have the ON <table> clause.",
        ),
        (
            "ALTER VECTOR INDEX i RENAME TO j",
            "ALTER VECTOR INDEX statement must have the ON <table> clause.",
        ),
    ]);
}

#[test]
fn a_dropped_index_name_may_not_be_a_path() {
    assert_service_replies(&[
        (
            "DROP VECTOR INDEX a.b.i ON KeyValue",
            "The DROP VECTOR INDEX statement requires an index name, not a path at [1:19]",
        ),
        (
            "DROP SEARCH INDEX IF EXISTS a.b.i ON KeyValue",
            "The DROP SEARCH INDEX statement requires an index name, not a path at [1:29]",
        ),
    ]);
    assert!(
        resolved("CREATE SEARCH INDEX a.b.i ON KeyValue(Value)")
            .starts_with("CreateIndexStmt a.b.i ON KeyValue SEARCH")
    );
}

#[test]
fn dropping_an_index_never_resolves_its_table() {
    assert!(
        resolved("DROP SEARCH INDEX IF EXISTS i ON no_such_table")
            .starts_with("DropIndexStmt i ON no_such_table SEARCH IF EXISTS")
    );
    assert!(resolved("DROP SEARCH INDEX i ON no_such_table").starts_with("DropIndexStmt i"));
    // Upstream's DropIndexStmt holds no table scan, so execution checks the table and the index.
    assert_diverging_replies(&[
        (
            "DROP SEARCH INDEX zz_si ON sq_scratch.zz_no_such_table",
            ACCEPTED_OUTRIGHT,
            "Not found: Table bigquerytest-503519:sq_scratch.zz_no_such_table",
        ),
        (
            "DROP SEARCH INDEX zz_si_absent ON sq_scratch.sweep",
            ACCEPTED_OUTRIGHT,
            "Not found: Search index zz_si_absent on table bigquerytest-503519:sq_scratch.sweep",
        ),
    ]);
}

#[test]
fn create_index_refuses_a_bad_option_or_column_list() {
    assert_service_replies(&[
        (
            "CREATE VECTOR INDEX i ON nested(arr)",
            "Vector Index options cannot be empty.",
        ),
        (
            "CREATE VECTOR INDEX i ON nested(arr) OPTIONS()",
            "Vector Index options cannot be empty.",
        ),
        (
            "CREATE VECTOR INDEX i ON nested(arr) OPTIONS(distance_type = 'COSINE')",
            "Index type is required.",
        ),
        (
            "CREATE VECTOR INDEX i ON nested(arr, st) OPTIONS(index_type = 'IVF')",
            " One and only one column is required to be indexed when creating vector index \
             at [1:32]",
        ),
        (
            "CREATE SEARCH INDEX i ON KeyValue(Value, Value)",
            "Column Value found multiple times in i at [1:42]",
        ),
    ]);
}

#[test]
fn an_alter_index_action_bigquery_lacks_is_refused_at_the_action() {
    assert_service_replies(&[
        (
            "ALTER SEARCH INDEX i ON KeyValue RENAME TO j",
            "RENAME TO not supported in ALTER SEARCH INDEX at [1:34]",
        ),
        (
            "ALTER VECTOR INDEX i ON KeyValue RENAME TO j",
            "RENAME TO not supported in ALTER VECTOR INDEX at [1:34]",
        ),
        (
            "ALTER SEARCH INDEX i ON KeyValue SET DEFAULT COLLATE 'und:ci'",
            "SET DEFAULT COLLATE not supported in ALTER SEARCH INDEX at [1:34]",
        ),
        (
            "ALTER SEARCH INDEX i ON KeyValue SET AS JSON '{}'",
            "ALTER SEARCH INDEX SET AS is not supported at [1:34]",
        ),
    ]);
}

#[test]
fn an_ai_or_plain_index_is_refused_before_its_table_is_read() {
    assert_service_replies(&[
        (
            "CREATE AI INDEX i ON no_such_table(a)",
            "CREATE AI INDEX is not supported",
        ),
        (
            "DROP AI INDEX IF EXISTS i ON no_such_table",
            "DROP AI INDEX is not supported",
        ),
        (
            "ALTER AI INDEX i ON no_such_table REBUILD",
            "Unsupported index type in ALTER INDEX statement: 3",
        ),
        (
            "CREATE INDEX i ON KeyValue(Value)",
            "CREATE INDEX is not supported at [1:1]",
        ),
    ]);
}

#[test]
fn an_alter_index_over_an_existing_table_resolves() {
    // BigQuery refuses these for the project's missing BACKGROUND reservation, which says
    // nothing about the statement.
    assert_resolves(&[
        "ALTER SEARCH INDEX i ON KeyValue REBUILD",
        "ALTER VECTOR INDEX i ON KeyValue SET OPTIONS(index_type = 'IVF')",
    ]);
}

#[test]
fn index_rules_over_unmeasured_domains_are_not_applied() {
    // BigQuery refuses each statement below. Its accepted analyzer and index_type values are
    // measured only in part, and the repeated-option refusal is not ordered against the catalog:
    // `'NOT_AN_ANALYZER' is not a valid value; failed to set 'analyzer' in SEARCH INDEX OPTIONS`,
    // `'NOT_A_TYPE' is not a valid value; failed to set 'index_type' in OPTIONS()` and
    // `'analyzer' is specified more than once in SEARCH INDEX OPTIONS`.
    assert_resolves(&[
        "CREATE SEARCH INDEX i ON KeyValue(Value) OPTIONS(analyzer = 'NOT_AN_ANALYZER')",
        "CREATE VECTOR INDEX i ON nested(arr) OPTIONS(index_type = 'NOT_A_TYPE')",
        "CREATE SEARCH INDEX i ON KeyValue(Value) \
         OPTIONS(analyzer = 'LOG_ANALYZER', analyzer = 'NO_OP_ANALYZER')",
        "CREATE VECTOR INDEX i ON KeyValue(Key) OPTIONS(index_type = 'IVF')",
    ]);
    // Neither column type rule's domain is measured.
    assert_diverging_replies(&[
        (
            "CREATE SEARCH INDEX i1 ON `sq_scratch.pk_t`(other)",
            ACCEPTED_OUTRIGHT,
            "The data type of column 'other' is INTEGER which is not in the list of data types to \
             index [STRING].",
        ),
        (
            "CREATE VECTOR INDEX i3 ON `sq_scratch.pk_t` (sub) \
             OPTIONS (index_type = 'IVF', distance_type = 'COSINE')",
            ACCEPTED_OUTRIGHT,
            "The vector index field must be either the generated embedding column or the array of \
             double when creating a vector index",
        ),
    ]);
}

#[test]
fn unmodelled_index_clauses_are_unsupported() {
    assert_unsupported(&[
        "CREATE SEARCH INDEX i ON KeyValue UNNEST(Value) (Value)",
        "CREATE SEARCH INDEX i ON KeyValue(Value) WITH CONNECTION `sq_scratch.conn`",
        "CREATE VECTOR INDEX i ON nested(arr) PARTITION BY arr OPTIONS(index_type = 'IVF')",
        "CREATE VECTOR INDEX i ON nested(ALL COLUMNS) OPTIONS(index_type = 'IVF')",
        "CREATE SEARCH INDEX i ON KeyValue(ALL COLUMNS WITH COLUMN OPTIONS(Value OPTIONS(k='v')))",
        "ALTER SEARCH INDEX i ON KeyValue ADD COLUMN c INT64",
    ]);
}
