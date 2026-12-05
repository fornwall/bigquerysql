use super::{assert_unsupported, catalog, err, reply, resolved};
use bigquerysql::analyze;

#[test]
fn a_missing_table_outranks_an_unknown_option_on_a_search_index_and_loses_on_a_vector_index() {
    assert_eq!(
        reply("CREATE SEARCH INDEX i ON no_such_table(Value) OPTIONS(zz_not_an_option = 1)"),
        "Table not found: no_such_table at [1:26]",
        "dry run 2026-09-16, `CREATE SEARCH INDEX zz_si ON sq_scratch.zz_no_such_table(c_string) \
         OPTIONS(zz_not_an_option = 1)` -> `Not found: Table \
         bigquerytest-503519:sq_scratch.zz_no_such_table was not found in location US`: the \
         catalog answers, not the option map",
    );
    assert_eq!(
        reply("CREATE VECTOR INDEX i ON no_such_table(arr) OPTIONS(zz_not_an_option = 1)"),
        "unsupported option zz_not_an_option",
        "dry run 2026-09-16, `CREATE VECTOR INDEX zz_vi ON sq_scratch.zz_no_such_table\
         (c_arr_float64) OPTIONS(zz_not_an_option = 1)` -> `unsupported option zz_not_an_option`: \
         the same shape, the opposite order",
    );
}

#[test]
fn an_alter_reads_a_vector_indexs_options_before_its_table_and_a_search_indexs_after() {
    assert_eq!(
        reply("ALTER SEARCH INDEX i ON no_such_table SET OPTIONS(zz_not_an_option = 1)"),
        "Table not found: no_such_table at [1:25]",
        "dry runs 2026-09-16: `ALTER SEARCH INDEX i ON sq_scratch.t SET OPTIONS(a=1)` -> `Not \
         found: Table bigquerytest-503519:sq_scratch.t was not found in location US`, where \
         `ALTER SEARCH INDEX zz_si ON sq_scratch.sweep SET OPTIONS(zz_not_an_option = 1)` over an \
         existing table reaches the BACKGROUND-reservation refusal, so a search index's option \
         names are never read during analysis",
    );
    assert_eq!(
        reply("ALTER VECTOR INDEX i ON no_such_table SET OPTIONS(zz_not_an_option = 1)"),
        "unsupported option zz_not_an_option",
        "dry run 2026-09-16, `ALTER VECTOR INDEX i ON sq_scratch.t SET OPTIONS(a=1)` -> \
         `unsupported option a`: the option check precedes the catalog, mirroring CREATE",
    );
}

#[test]
fn a_search_index_option_name_is_refused_at_its_position_and_a_vector_one_without_a_position() {
    let search = err("CREATE SEARCH INDEX i ON KeyValue(Value) OPTIONS(zz_not_an_option = 1)");
    assert_eq!(
        search.bigquery_string(),
        "Unknown option: zz_not_an_option at [1:50]",
        "dry run 2026-09-16: `CREATE SEARCH INDEX zz_si ON sq_scratch.sweep(c_string) \
         OPTIONS(zz_not_an_option = 1)` -> `Unknown option: zz_not_an_option at [1:65]`, at the \
         option name",
    );
    let vector = err("CREATE VECTOR INDEX i ON nested(arr) OPTIONS(zz_not_an_option = 1)");
    assert_eq!(vector.span(), None);
    assert_eq!(
        vector.bigquery_string(),
        "unsupported option zz_not_an_option"
    );
}

#[test]
fn the_two_index_kinds_word_an_option_type_mismatch_differently() {
    assert_eq!(
        reply("CREATE SEARCH INDEX i ON KeyValue(Value) OPTIONS(analyzer = 1)"),
        "Option analyzer value has type INT64 which cannot be coerced to expected type STRING \
         at [1:61]",
        "dry run 2026-09-16: `... OPTIONS(analyzer = 1)` -> the same sentence at [1:76]",
    );
    assert_eq!(
        reply("CREATE VECTOR INDEX i ON nested(arr) OPTIONS(index_type = 1)"),
        "Expected type STRING; found INT64; failed to set 'index_type' in OPTIONS() at [1:59]",
        "dry run 2026-09-16: `... OPTIONS(index_type = 1)` -> the same sentence at [1:83]. Two \
         dialects, one statement family",
    );
}

#[test]
fn a_create_clause_refusal_keeps_the_leading_space_the_service_writes() {
    for (sql, sentence) in [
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
    ] {
        assert_eq!(
            reply(sql),
            sentence,
            "dry runs 2026-09-16 against bigquerytest-503519, each sentence read out of the \
             cached reply rather than the tab-separated ledger, which loses the leading space",
        );
    }
}

#[test]
fn or_replace_is_accepted_on_a_vector_index_and_refused_on_a_search_index() {
    assert!(
        resolved("CREATE OR REPLACE VECTOR INDEX i ON nested(arr) OPTIONS(index_type = 'IVF')")
            .starts_with("CreateIndexStmt i ON nested VECTOR CREATE_OR_REPLACE"),
        "dry run 2026-09-16: `CREATE OR REPLACE VECTOR INDEX zz_vi ON \
         sq_scratch.sweep(c_arr_float64) OPTIONS(index_type = 'IVF', distance_type = 'COSINE')` \
         is accepted outright",
    );
}

#[test]
fn both_create_guards_together_answer_the_sentence_that_names_create_index() {
    assert_eq!(
        reply(
            "CREATE OR REPLACE VECTOR INDEX IF NOT EXISTS i ON nested(arr) \
             OPTIONS(index_type = 'IVF')"
        ),
        "CREATE INDEX cannot have both OR REPLACE and IF NOT EXISTS at [1:1]",
        "dry run 2026-09-16: the sentence says CREATE INDEX even for a vector index",
    );
}

#[test]
fn the_missing_on_clause_outranks_every_other_rule_a_drop_or_an_alter_reads() {
    assert_eq!(
        reply("DROP SEARCH INDEX a.b.i"),
        "DROP SEARCH INDEX statement must have the ON <table> clause.",
        "dry run 2026-09-16: `DROP SEARCH INDEX a.b.zz_si` answers the ON-clause sentence, not \
         the path refusal that `DROP SEARCH INDEX a.b.zz_si ON sq_scratch.sweep` earns",
    );
    assert_eq!(
        reply("ALTER VECTOR INDEX i RENAME TO j"),
        "ALTER VECTOR INDEX statement must have the ON <table> clause.",
        "dry run 2026-09-16: `ALTER SEARCH INDEX i RENAME TO j` answers the ON-clause sentence, \
         so this unpositioned rule outranks the positioned RENAME TO gate",
    );
}

#[test]
fn a_dropped_index_is_named_and_never_a_path_while_a_created_one_may_be_a_path() {
    assert_eq!(
        reply("DROP VECTOR INDEX a.b.i ON KeyValue"),
        "The DROP VECTOR INDEX statement requires an index name, not a path at [1:19]",
    );
    assert_eq!(
        reply("DROP SEARCH INDEX IF EXISTS a.b.i ON KeyValue"),
        "The DROP SEARCH INDEX statement requires an index name, not a path at [1:29]",
        "dry run 2026-09-16: the guard moves the position onto the name it reads",
    );
    assert!(
        resolved("CREATE SEARCH INDEX a.b.i ON KeyValue(Value)")
            .starts_with("CreateIndexStmt a.b.i ON KeyValue SEARCH"),
        "dry run 2026-09-16: `CREATE SEARCH INDEX a.b.zz_si ON sq_scratch.sweep(c_string)` is \
         accepted outright, so a created index name is not constrained to one part",
    );
}

#[test]
fn the_guard_on_a_dropped_index_covers_a_missing_table_because_no_table_is_resolved() {
    assert!(
        resolved("DROP SEARCH INDEX IF EXISTS i ON no_such_table")
            .starts_with("DropIndexStmt i ON no_such_table SEARCH IF EXISTS"),
        "dry run 2026-09-16: `DROP SEARCH INDEX IF EXISTS zz_si ON sq_scratch.zz_no_such_table` \
         is accepted outright",
    );
    assert!(
        resolved("DROP SEARCH INDEX i ON no_such_table").starts_with("DropIndexStmt i"),
        "dry run 2026-09-16: unguarded the service answers `Not found: Table \
         bigquerytest-503519:sq_scratch.zz_no_such_table`, without the `was not found in \
         location US` tail the CREATE form carries. Upstream's ResolvedDropIndexStmt holds no \
         table scan and this port resolves no table either, so that refusal and the `Not found: \
         Search index zz_si_absent on table bigquerytest-503519:sq_scratch.sweep` the service \
         answers when the table does exist are both raised by \
         `Database::check_and_classify_ddl` in smallquery-engine, pinned over the wire by \
         `statements/data-definition-language/index-ddl.yml`",
    );
}

#[test]
fn a_vector_index_wants_options_an_index_type_and_exactly_one_column() {
    for (sql, sentence) in [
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
    ] {
        assert_eq!(reply(sql), sentence, "for `{sql}`");
    }
}

#[test]
fn a_repeated_column_names_the_index_and_answers_at_its_second_mention() {
    assert_eq!(
        reply("CREATE SEARCH INDEX i ON KeyValue(Value, Value)"),
        "Column Value found multiple times in i at [1:42]",
        "dry run 2026-09-16: `CREATE SEARCH INDEX zz_si ON sq_scratch.sweep(c_string, c_string)` \
         -> `Column c_string found multiple times in zz_si at [1:57]`",
    );
}

#[test]
fn an_alter_index_action_the_service_gates_answers_at_the_action() {
    for (sql, sentence) in [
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
    ] {
        assert_eq!(reply(sql), sentence, "for `{sql}`");
    }
}

#[test]
fn the_ai_spelling_is_refused_without_a_position_before_any_table_is_read() {
    for (sql, sentence) in [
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
    ] {
        let error = err(sql);
        assert_eq!(error.span(), None, "for `{sql}`");
        assert_eq!(error.bigquery_string(), sentence, "for `{sql}`");
    }
}

#[test]
fn a_plain_create_index_is_refused_at_the_statement() {
    assert_eq!(
        reply("CREATE INDEX i ON KeyValue(Value)"),
        "CREATE INDEX is not supported at [1:1]",
    );
}

#[test]
fn an_alter_index_over_a_table_that_exists_resolves_where_the_service_wants_a_reservation() {
    for sql in [
        "ALTER SEARCH INDEX i ON KeyValue REBUILD",
        "ALTER VECTOR INDEX i ON KeyValue SET OPTIONS(index_type = 'IVF')",
    ] {
        analyze(sql, &catalog()).unwrap_or_else(|error| {
            panic!(
                "`{sql}` resolves. Every ALTER on bigquerytest-503519 answers `Cannot alter \
                 {{search,vector}} index on table sweep because there is no BACKGROUND \
                 reservation.` (dry runs 2026-09-16), which states the project's edition rather \
                 than anything about the statement, so it is not ported: {error:?}"
            )
        });
    }
}

#[test]
fn an_index_option_value_set_is_unmeasured_so_a_bad_value_resolves() {
    for (sql, service) in [
        (
            "CREATE SEARCH INDEX i ON KeyValue(Value) OPTIONS(analyzer = 'NOT_AN_ANALYZER')",
            "'NOT_AN_ANALYZER' is not a valid value; failed to set 'analyzer' in SEARCH INDEX \
             OPTIONS",
        ),
        (
            "CREATE VECTOR INDEX i ON nested(arr) OPTIONS(index_type = 'NOT_A_TYPE')",
            "'NOT_A_TYPE' is not a valid value; failed to set 'index_type' in OPTIONS() at [1:70]",
        ),
    ] {
        analyze(sql, &catalog()).unwrap_or_else(|error| {
            panic!(
                "`{sql}` resolves. The service answers `{service}` (dry runs 2026-09-16), but the \
                 accepted value sets are open: only IVF and TREE_AH are measured for index_type \
                 and only LOG_ANALYZER for analyzer, so the rule is not closed over its input \
                 domain: {error:?}"
            )
        });
    }
}

#[test]
fn a_repeated_index_option_name_resolves_because_its_order_is_unmeasured() {
    let sql = "CREATE SEARCH INDEX i ON KeyValue(Value) \
               OPTIONS(analyzer = 'LOG_ANALYZER', analyzer = 'NO_OP_ANALYZER')";
    analyze(sql, &catalog()).unwrap_or_else(|error| {
        panic!(
            "`{sql}` resolves. The service answers `'analyzer' is specified more than once in \
             SEARCH INDEX OPTIONS` (dry run 2026-09-16), unpositioned, but no statement measured \
             so far places that sentence against the catalog or the option map, so it is not \
             ordered against the rules it would interact with: {error:?}"
        )
    });
}

#[test]
fn the_column_shape_a_vector_index_demands_is_not_read() {
    let sql = "CREATE VECTOR INDEX i ON KeyValue(Key) OPTIONS(index_type = 'IVF')";
    analyze(sql, &catalog()).unwrap_or_else(|error| {
        panic!(
            "`{sql}` resolves over an INT64 column. The service answers `The vector index field \
             must be either the generated embedding column or the array of double when creating \
             a vector index` (cached dry run), and a search index over an INT64 column answers \
             `The data type of column 'other' is INTEGER which is not in the list of data types \
             to index [STRING].`; neither sentence's full type domain has been measured: {error:?}"
        )
    });
}

#[test]
fn the_index_clauses_this_port_does_not_model_stay_at_the_frontier() {
    assert_unsupported(&[
        "CREATE SEARCH INDEX i ON KeyValue UNNEST(Value) (Value)",
        "CREATE SEARCH INDEX i ON KeyValue(Value) WITH CONNECTION `sq_scratch.conn`",
        "CREATE VECTOR INDEX i ON nested(arr) PARTITION BY arr OPTIONS(index_type = 'IVF')",
        "CREATE VECTOR INDEX i ON nested(ALL COLUMNS) OPTIONS(index_type = 'IVF')",
        "CREATE SEARCH INDEX i ON KeyValue(ALL COLUMNS WITH COLUMN OPTIONS(Value OPTIONS(k='v')))",
        "ALTER SEARCH INDEX i ON KeyValue ADD COLUMN c INT64",
    ]);
}
