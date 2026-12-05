use super::{catalog, err, reply, resolved};
use bigquerysql::analyze;

fn accepted(sql: &str) {
    analyze(sql, &catalog()).unwrap_or_else(|e| panic!("`{sql}` should resolve: {e:?}"));
}

#[test]
fn an_option_map_outranks_the_connection_name_and_the_dataset_lookup() {
    assert_eq!(
        reply("CREATE CONNECTION zz_bare_conn OPTIONS(zz_not_an_option = 1)"),
        "Unknown option: zz_not_an_option at [1:40]",
        "dry run 2026-09-16, the same statement: the option map beats `connection name \
         \"zz_bare_conn\" cannot be resolved: cannot determine project name or location.`, which \
         `CREATE CONNECTION zz_bare_conn OPTIONS(connection_type = 'CLOUD_RESOURCE')` answers \
         instead",
    );
    assert_eq!(
        reply("CREATE EXTERNAL SCHEMA zz_ext_probe OPTIONS(zz_not_an_option = 1)"),
        "Unknown option: zz_not_an_option at [1:45]",
        "dry run 2026-09-16, the same statement, where `CREATE EXTERNAL SCHEMA zz_ext_probe \
         OPTIONS(description = 'x')` answers `CREATE EXTERNAL SCHEMA requires the option: \
         external_source` and `CREATE EXTERNAL SCHEMA sq_scratch OPTIONS(zz_not_an_option = 1)` \
         over a dataset that exists still answers the option map at [1:43] rather than `Already \
         Exists: Dataset`",
    );
    assert_eq!(
        reply("UNDROP SCHEMA zz_no_such_ds OPTIONS(zz_not_an_option = 1)"),
        "Unknown option: zz_not_an_option at [1:37]",
        "dry run 2026-09-17, the same statement, where `UNDROP SCHEMA zz_no_such_ds OPTIONS()` \
         answers `Not found: Dataset bigquerytest-503519:zz_no_such_ds`",
    );
}

#[test]
fn the_two_or_replace_refusals_of_this_family_differ_in_position_and_in_rank() {
    let external = err("CREATE OR REPLACE EXTERNAL SCHEMA es OPTIONS(zz_not_an_option = 1)");
    assert_eq!(
        external.bigquery_string(),
        "OR REPLACE is not allowed with CREATE EXTERNAL SCHEMA. at [1:1]",
        "dry run 2026-09-17, `CREATE OR REPLACE EXTERNAL SCHEMA zz_ext_probe \
         OPTIONS(zz_not_an_option = 1)`: positioned at the statement, and it outranks the option \
         map. `CREATE OR REPLACE EXTERNAL SCHEMA IF NOT EXISTS zz_ext_probe \
         OPTIONS(external_source = '...')` answers the same sentence, so OR REPLACE is read \
         before the guard combination",
    );
    let connection = err("CREATE OR REPLACE CONNECTION zz_bare_conn OPTIONS(zz_not_an_option = 1)");
    assert_eq!(
        connection.bigquery_string(),
        "Unknown option: zz_not_an_option at [1:51]",
        "dry run 2026-09-17, the same statement: the connection twin is NOT positioned, so the \
         option map -- a resolver rule -- answers first and the refusal itself only lands after \
         resolution",
    );
    assert_eq!(
        reply("CREATE OR REPLACE CONNECTION zz_bare_conn OPTIONS(connection_type = 'X')"),
        "CREATE OR REPLACE CONNECTION is not supported",
        "dry run 2026-09-17, `CREATE OR REPLACE CONNECTION zz_bare_conn \
         OPTIONS(connection_type = 'CLOUD_RESOURCE')`: once the option list resolves, the \
         unpositioned refusal outranks the bare-name refusal the same name earns without \
         OR REPLACE",
    );
    assert_eq!(
        err("CREATE OR REPLACE CONNECTION zz_bare_conn OPTIONS(connection_type = 'X')").span(),
        None,
    );
}

#[test]
fn the_connection_guard_combination_is_positioned_where_or_replace_alone_is_not() {
    assert_eq!(
        reply(
            "CREATE OR REPLACE CONNECTION IF NOT EXISTS zz_bare_conn \
             OPTIONS(zz_not_an_option = 1)"
        ),
        "OR REPLACE and IF NOT EXISTS are mutually exclusive for CREATE CONNECTION. at [1:1]",
        "dry run 2026-09-17, the same statement: the combination is refused at the statement and \
         beats the option map, where OR REPLACE alone does not",
    );
}

#[test]
fn a_dataset_namespace_reads_its_project_before_anything_else_in_the_statement() {
    for sql in [
        "CREATE EXTERNAL SCHEMA `a.b.c` OPTIONS(zz_not_an_option = 1)",
        "UNDROP SCHEMA `a.b.c` OPTIONS(zz_not_an_option = 1)",
        "ALTER EXTERNAL SCHEMA `a.b.c` SET OPTIONS(zz_not_an_option = 1)",
        "DROP EXTERNAL SCHEMA IF EXISTS `a.b.c`",
    ] {
        assert_eq!(
            reply(sql),
            "Invalid project ID 'a.b'. Project IDs must contain 6-63 lowercase letters, digits, \
             or dashes. Some project IDs also include domain name separated by a colon. IDs must \
             start with a letter and may not end with a dash.",
            "{sql}: dry runs 2026-09-16 and 2026-09-17 on all four spellings. An external schema \
             lives in the dataset namespace, so a three-part name reads `a.b` as the project, \
             and the shape refusal beats the option map, the connection clause and the dataset \
             lookup alike",
        );
        assert_eq!(err(sql).span(), None, "{sql}");
    }
    accepted("CREATE EXTERNAL SCHEMA `bigquerytest-503519.ds` OPTIONS(external_source = 'x')");
}

#[test]
fn a_colon_the_service_cannot_read_as_a_domain_is_a_colon_in_the_dataset_name() {
    for sql in [
        "DROP EXTERNAL SCHEMA `FOO:bar.ds`",
        "DROP EXTERNAL SCHEMA `foo_bar:baz.ds`",
        "DROP EXTERNAL SCHEMA `google-com:foo.ds`",
        "DROP EXTERNAL SCHEMA `:foo.ds`",
        "DROP EXTERNAL SCHEMA `zz:ds`",
        "DROP EXTERNAL SCHEMA `bigquerytest-503519.zz:ds`",
        "DROP EXTERNAL SCHEMA `a.b.zz:ds`",
        "DROP EXTERNAL SCHEMA `goo.com:foo.zz:ds`",
        "DROP EXTERNAL SCHEMA `a:b.c.ds`",
    ] {
        let written = sql
            .trim_start_matches("DROP EXTERNAL SCHEMA `")
            .trim_end_matches('`');
        assert_eq!(
            reply(sql),
            format!(
                "Project name needs to be separated by dot from dataset name, not by colon in \
                 Dataset name \"{written}\"."
            ),
            "{sql}: dry runs 2026-09-17 on all nine. A colon is read as the domain separator of \
             a project id only when what precedes it carries a dot; `google-com:foo` is inside \
             the project-id character set and still answers this. A colon in the dataset part \
             answers it before the project shape does, which `a.b.zz:ds` shows against \
             `Invalid project ID 'a.b'`",
        );
        assert_eq!(err(sql).span(), None, "{sql}");
    }
    for sql in [
        "UNDROP SCHEMA `FOO:bar.ds`",
        "UNDROP SCHEMA `FOO:bar.ds` OPTIONS(zz_not_an_option = 1)",
        "UNDROP SCHEMA `FOO:bar.ds` FOR SYSTEM_TIME AS OF (SELECT CURRENT_TIMESTAMP())",
        "CREATE EXTERNAL SCHEMA `FOO:bar.ds` OPTIONS(external_source = 'x')",
        "ALTER EXTERNAL SCHEMA `FOO:bar.ds` SET OPTIONS(description = 'x')",
    ] {
        assert_eq!(
            reply(sql),
            "Project name needs to be separated by dot from dataset name, not by colon in Dataset \
             name \"FOO:bar.ds\".",
            "{sql}: dry runs 2026-09-17 -- every verb of the dataset namespace shares the \
             sentence, and it outranks the option map and the snapshot alike",
        );
    }
}

#[test]
fn a_project_domain_is_whatever_carries_a_dot_and_only_the_id_half_is_character_checked() {
    for sql in [
        "DROP EXTERNAL SCHEMA `GOOGLE.com:foo.ds`",
        "DROP EXTERNAL SCHEMA `foo_bar.com:baz.ds`",
        "DROP EXTERNAL SCHEMA `google.com:foo.ds`",
    ] {
        accepted(sql);
    }
    for (sql, project) in [
        ("DROP EXTERNAL SCHEMA `google.com:FOO.ds`", "google.com:FOO"),
        ("DROP EXTERNAL SCHEMA `google.com:.ds`", "google.com:"),
        ("DROP EXTERNAL SCHEMA `a.b:c:d.ds`", "a.b:c:d"),
        (
            "DROP EXTERNAL SCHEMA `google.com:foo:bar.ds`",
            "google.com:foo:bar",
        ),
    ] {
        assert_eq!(
            reply(sql),
            format!(
                "Invalid project ID '{project}'. Project IDs must contain 6-63 lowercase \
                 letters, digits, or dashes. Some project IDs also include domain name separated \
                 by a colon. IDs must start with a letter and may not end with a dash."
            ),
            "{sql}: dry runs 2026-09-17. `GOOGLE.com:foo` and `foo_bar.com:baz` both answer \
             `Not found: Project`, so an upper-case letter and an underscore pass in the domain \
             half and are refused in the id half. The FIRST colon splits the two, so a second \
             colon lands in the id half, and the sentence quotes the whole project back",
        );
        assert_eq!(err(sql).span(), None, "{sql}");
    }
}

#[test]
fn a_connection_clause_is_resolved_before_an_external_schemas_option_map() {
    assert_eq!(
        reply(
            "CREATE EXTERNAL SCHEMA es WITH CONNECTION no_such_conn \
             OPTIONS(zz_not_an_option = 1)"
        ),
        "Connection not found: no_such_conn at [1:43]",
        "dry run 2026-09-17, `CREATE EXTERNAL SCHEMA zz_ext_probe WITH CONNECTION \
         `us.zz_no_such_conn` OPTIONS(zz_not_an_option = 1)` -> `Not found: Connection \
         zz_no_such_conn`: the connection outranks the option map. The service's sentence names \
         only the last part of the path and carries no position; this port raises the \
         catalog-wide `Connection not found:` that every other WITH CONNECTION site raises, and \
         smallquery-engine's `FrontendCatalog::missing_object_sentence_read_at` remaps only \
         tables, datasets and property graphs",
    );
}

#[test]
fn a_required_option_is_read_last_and_each_statement_names_it_differently() {
    assert_eq!(
        reply("CREATE CONNECTION `us.c` OPTIONS(description = 'x')"),
        "CREATE CONNECTION must specify a type",
        "dry run 2026-09-17, the same statement with `us.zz_conn_probe`",
    );
    assert_eq!(
        reply("CREATE EXTERNAL SCHEMA sq_scratch OPTIONS(description = 'x')"),
        "CREATE EXTERNAL SCHEMA requires the option: external_source",
        "dry run 2026-09-17, the same statement over a dataset that exists, so the requirement \
         also outranks `Already Exists: Dataset bigquerytest-503519:sq_scratch`, which the same \
         name answers once `external_source` is written",
    );
}

#[test]
fn a_one_part_connection_name_is_refused_under_every_verb_and_a_two_part_one_is_not() {
    for sql in [
        "CREATE CONNECTION zz_bare_conn OPTIONS(connection_type = 'CLOUD_RESOURCE')",
        "ALTER CONNECTION zz_bare_conn SET OPTIONS(description = 'x')",
        "DROP CONNECTION zz_bare_conn",
        "DROP CONNECTION IF EXISTS zz_bare_conn",
    ] {
        assert_eq!(
            reply(sql),
            "connection name \"zz_bare_conn\" cannot be resolved: cannot determine project name \
             or location.",
            "{sql}: dry runs 2026-09-16 on the CREATE and the guarded DROP, and the ALTER \
             spelling is cached from an earlier run",
        );
    }
    for sql in [
        "CREATE CONNECTION `us.c` OPTIONS(connection_type = 'CLOUD_RESOURCE')",
        "CREATE CONNECTION `a.b.c.d` OPTIONS(connection_type = 'CLOUD_RESOURCE')",
        "CREATE CONNECTION `zz_not_a_region.c` OPTIONS(connection_type = 'CLOUD_RESOURCE')",
        "ALTER CONNECTION `a.b.c.d` SET OPTIONS(description = 'x')",
        "DROP CONNECTION `us.zz_no_such_conn`",
    ] {
        accepted(sql);
    }
}

#[test]
fn a_connection_is_never_resolved_during_analysis_so_if_exists_changes_nothing() {
    for sql in [
        "ALTER CONNECTION `us.zz_no_such_conn` SET OPTIONS(description = 'x')",
        "ALTER CONNECTION IF EXISTS `us.zz_no_such_conn` SET OPTIONS(description = 'x')",
        "DROP CONNECTION `us.zz_no_such_conn`",
        "DROP CONNECTION IF EXISTS `us.zz_no_such_conn`",
    ] {
        accepted(sql);
    }
}

#[test]
fn a_connection_and_an_external_schema_lose_option_names_when_they_are_altered() {
    assert_eq!(
        reply("ALTER CONNECTION `us.c` SET OPTIONS(connection_type = 'CLOUD_RESOURCE')"),
        "Unknown option: connection_type at [1:37]",
        "dry run 2026-09-16, `ALTER CONNECTION IF EXISTS `us.zz_no_such_conn` SET \
         OPTIONS(connection_type = 'CLOUD_RESOURCE')` -> `Unknown option: connection_type at \
         [1:61]`",
    );
    assert_eq!(
        reply("ALTER EXTERNAL SCHEMA es SET OPTIONS(external_source = 'x')"),
        "Unknown option: external_source at [1:38]",
        "dry run 2026-09-16, `ALTER EXTERNAL SCHEMA IF EXISTS zz_no_such_ext SET \
         OPTIONS(external_source = ...)`",
    );
    assert_eq!(
        reply("ALTER EXTERNAL SCHEMA es SET OPTIONS(location = 'US')"),
        "Unknown option: location at [1:38]",
        "dry run 2026-09-17, `ALTER EXTERNAL SCHEMA IF EXISTS zz_no_such_ext SET \
         OPTIONS(location = 1)` -> `Unknown option: location at [1:60]`, where the CREATE form \
         takes `location` and answers `Expected type STRING; found INT64; failed to set \
         'location' in OPTIONS()`",
    );
    for sql in [
        "ALTER CONNECTION `us.c` SET OPTIONS(labels = [('a', 'b')])",
        "ALTER CONNECTION `us.c` SET OPTIONS(kms_key_name = 'k')",
    ] {
        assert!(
            reply(sql).starts_with("Unknown option: "),
            "{sql}: dry runs 2026-09-17 -- `labels` and `kms_key_name` are table options that an \
             ALTER CONNECTION does not accept",
        );
    }
}

#[test]
fn use_longest_match_passes_the_option_map_and_is_refused_per_list_afterwards() {
    for (sql, sentence) in [
        (
            "CREATE CONNECTION `us.c` OPTIONS(connection_type = 'X', use_longest_match = true)",
            "Unsupported option 'use_longest_match' in Create Connection OPTIONS",
        ),
        (
            "CREATE EXTERNAL SCHEMA es OPTIONS(external_source = 'x', use_longest_match = true)",
            "Unsupported option 'use_longest_match' in schema OPTIONS",
        ),
        (
            "UNDROP SCHEMA ds OPTIONS(use_longest_match = true)",
            "Unsupported option 'use_longest_match' in UNDROP OPTIONS",
        ),
    ] {
        assert_eq!(
            reply(sql),
            sentence,
            "{sql}: dry runs 2026-09-17 on all three, each naming its own list. The name itself \
             is in every list -- `use_longest_match = 1` answers `Option use_longest_match value \
             has type INT64 which cannot be coerced to expected type BOOL` under each of them",
        );
        assert_eq!(err(sql).span(), None, "{sql}");
    }
}

#[test]
fn a_repeated_option_name_is_worded_per_statement_and_undrop_has_no_such_rule() {
    assert_eq!(
        reply(
            "CREATE CONNECTION `us.c` \
             OPTIONS(connection_type = 'A', connection_type = 'B')"
        ),
        "'connection_type' is specified more than once in Create Connection OPTIONS",
        "dry run 2026-09-16, `CREATE CONNECTION `us.zz_conn_probe` OPTIONS(connection_type = \
         'CLOUD_RESOURCE', connection_type = 'CLOUD_SQL')`, mixed case and all",
    );
    assert_eq!(
        reply("CREATE EXTERNAL SCHEMA es OPTIONS(external_source = 'a', external_source = 'b')"),
        "'external_source' is specified more than once in schema OPTIONS",
        "dry run 2026-09-16: the noun is `schema`, where the connection says `Create Connection`",
    );
    accepted("UNDROP SCHEMA ds OPTIONS(location = 'a', location = 'b')");
}

#[test]
fn an_altered_connection_and_an_altered_external_schema_name_two_more_option_lists() {
    for (sql, sentence) in [
        (
            "ALTER CONNECTION `us.c` SET OPTIONS(description = 'x', description = 'y')",
            "'description' is specified more than once in Alter Connection OPTIONS",
        ),
        (
            "ALTER CONNECTION `us.c` SET OPTIONS(friendly_name = 'x', FRIENDLY_NAME = 'y')",
            "'friendly_name' is specified more than once in Alter Connection OPTIONS",
        ),
        (
            "ALTER CONNECTION `us.c` SET OPTIONS(use_longest_match = true)",
            "Unsupported option 'use_longest_match' in Alter Connection OPTIONS",
        ),
        (
            "ALTER CONNECTION `us.c` SET OPTIONS(description = (SELECT 'x'))",
            "Expected constant expression but found unsupported statement or clause; failed to \
             evaluate 'description' in Alter Connection OPTIONS",
        ),
        (
            "ALTER EXTERNAL SCHEMA es SET OPTIONS(description = 'x', description = 'y')",
            "'description' is specified more than once in external schema OPTIONS",
        ),
        (
            "ALTER EXTERNAL SCHEMA es SET OPTIONS(use_longest_match = true)",
            "Unsupported option 'use_longest_match' in external schema OPTIONS",
        ),
        (
            "ALTER EXTERNAL SCHEMA es SET OPTIONS(description = (SELECT 'x'))",
            "Expected constant expression but found unsupported statement or clause; failed to \
             evaluate 'description' in external schema OPTIONS",
        ),
    ] {
        assert_eq!(
            reply(sql),
            sentence,
            "{sql}: dry runs 2026-09-17 over `us.zz_no_such_conn` and `zz_no_such_ext`. These \
             are the fourth and fifth nouns of the family: an altered connection says `Alter \
             Connection` where the created one says `Create Connection`, and an altered external \
             schema says `external schema` where the created one says `schema`",
        );
        assert_eq!(err(sql).span(), None, "{sql}");
    }
}

#[test]
fn an_altered_option_list_is_read_once_left_to_right_under_the_connection_name() {
    assert_eq!(
        reply(
            "ALTER EXTERNAL SCHEMA es SET OPTIONS(description = 'x', description = 'y', \
             use_longest_match = true)"
        ),
        "'description' is specified more than once in external schema OPTIONS",
        "dry run 2026-09-17: the repeat is at the second option and use_longest_match at the \
         third, so the repeat answers",
    );
    assert_eq!(
        reply(
            "ALTER EXTERNAL SCHEMA es SET OPTIONS(use_longest_match = true, description = \
             (SELECT 'x'))"
        ),
        "Unsupported option 'use_longest_match' in external schema OPTIONS",
        "dry run 2026-09-17: one left-to-right pass reads each option for its name, then for a \
         repeat, then for a constant value, so the first option's name answers",
    );
    assert_eq!(
        reply(
            "ALTER EXTERNAL SCHEMA es SET OPTIONS(description = (SELECT 'x'), description = 'y')"
        ),
        "Expected constant expression but found unsupported statement or clause; failed to \
         evaluate 'description' in external schema OPTIONS",
        "dry run 2026-09-17: and the first option's value answers before the second is seen",
    );
    assert_eq!(
        reply(
            "ALTER CONNECTION `us.c` SET OPTIONS(zz_not_an_option = 1, description = 'x', \
               description = 'y')"
        ),
        "Unknown option: zz_not_an_option at [1:37]",
        "dry run 2026-09-17, `ALTER CONNECTION IF EXISTS `us.zz_no_such_conn` SET \
         OPTIONS(zz_not_an_option = 1, description = 'x', description = 'y')` -> `Unknown \
         option: zz_not_an_option at [1:61]`: the option map outranks the repeat rule",
    );
    for sql in [
        "ALTER CONNECTION zz_bare_conn SET OPTIONS(description = 'x', description = 'y')",
        "ALTER CONNECTION zz_bare_conn SET OPTIONS(use_longest_match = true)",
    ] {
        assert_eq!(
            reply(sql),
            "connection name \"zz_bare_conn\" cannot be resolved: cannot determine project name \
             or location.",
            "{sql}: dry runs 2026-09-17 -- the name refusal outranks both option rules",
        );
    }
}

#[test]
fn an_undrop_snapshot_is_read_for_its_type_wherever_it_is_not_a_timestamp() {
    const EVIDENCE: &str = "dry runs on bigquerytest-503519, 2026-09-17, over `sq_scratch` and \
        `zz_no_such_ds`, positioned at [1:48] and [1:51] for those longer written names. UNDROP \
        SCHEMA answers the positioned type sentence for every non-TIMESTAMP type measured on it \
        and accepts only a TIMESTAMP or a STRING literal: it never reaches the unpositioned cast \
        sentence a CLONE, COPY or query snapshot answers for a cast-less type, and it does not \
        split on literalness, since `1` and `IF(TRUE, 1, 2)`, `1.5` and `IF(TRUE, 1.5, 2.5)`, \
        `DATE '2026-09-16'` and `CURRENT_DATE()`, `DATETIME '2026-09-16'` and \
        `CURRENT_DATETIME()` are each one reply. `NULL` and `CAST(NULL AS INT64)` answer it \
        naming INT64, where the two table paths answer `'FOR SYSTEM_TIME AS OF' expression for \
        table '...' is NULL.` instead";

    for (expression, ty) in [
        ("1", "INT64"),
        ("IF(TRUE, 1, 2)", "INT64"),
        ("1.5", "FLOAT64"),
        ("IF(TRUE, 1.5, 2.5)", "FLOAT64"),
        ("1/0", "FLOAT64"),
        ("NUMERIC '1'", "NUMERIC"),
        ("BIGNUMERIC '1'", "BIGNUMERIC"),
        ("TRUE", "BOOL"),
        ("b'x'", "BYTES"),
        ("TIME '12:00:00'", "TIME"),
        ("DATE '2026-09-16'", "DATE"),
        ("CURRENT_DATE()", "DATE"),
        ("DATETIME '2026-09-16'", "DATETIME"),
        ("CURRENT_DATETIME()", "DATETIME"),
        ("CONCAT('2026-', '09-15')", "STRING"),
        ("JSON '1'", "JSON"),
        ("[1,2]", "ARRAY<INT64>"),
        ("STRUCT(1 AS a)", "STRUCT<a INT64>"),
        ("INTERVAL 1 DAY", "INTERVAL"),
        ("RANGE<DATE> '[2026-01-01, 2026-02-01)'", "RANGE<DATE>"),
        ("ST_GEOGPOINT(0,0)", "GEOGRAPHY"),
        ("NULL", "INT64"),
        ("CAST(NULL AS INT64)", "INT64"),
        ("ERROR('x')", "INT64"),
        ("IF(TRUE, NULL, NULL)", "INT64"),
    ] {
        let sql = format!("UNDROP SCHEMA ds FOR SYSTEM_TIME AS OF {expression}");
        assert_eq!(
            reply(&sql),
            format!(
                "FOR SYSTEM_TIME AS OF must be of type TIMESTAMP but was of type {ty} at [1:40]"
            ),
            "{EVIDENCE}\nfor `{sql}`",
        );
    }
    accepted("UNDROP SCHEMA ds FOR SYSTEM_TIME AS OF '2026-09-16'");
    accepted("UNDROP SCHEMA ds FOR SYSTEM_TIME AS OF CURRENT_TIMESTAMP()");
    assert_eq!(
        reply("UNDROP SCHEMA ds FOR SYSTEM_TIME AS OF 1 OPTIONS(zz_not_an_option = 1)"),
        "FOR SYSTEM_TIME AS OF must be of type TIMESTAMP but was of type INT64 at [1:40]",
        "`UNDROP SCHEMA zz_no_such_ds FOR SYSTEM_TIME AS OF 1 OPTIONS(zz_not_an_option = 1)` -> \
         `FOR SYSTEM_TIME AS OF must be of type TIMESTAMP but was of type INT64 at [1:51]` (dry \
         run 2026-09-17): the snapshot's type is read before the option map",
    );
}

#[test]
fn the_undrop_rules_this_fork_does_not_reproduce() {
    accepted("UNDROP SCHEMA ds FOR SYSTEM_TIME AS OF TIMESTAMP '2020-01-01'");
    accepted("UNDROP SCHEMA IF NOT EXISTS ds");
    accepted("UNDROP SCHEMA no_such_ds");
    assert!(
        analyze(
            "UNDROP SCHEMA ds OPTIONS(location = 'a', location = 'b')",
            &catalog()
        )
        .is_ok(),
        "`UNDROP SCHEMA zz_no_such_ds OPTIONS(location = 'a', location = 'b')` answers `Invalid \
         location 'b' at [1:1]` (dry run 2026-09-17) -- the last write wins and the value is then \
         checked against the service's location list, which is not closed over its input domain \
         here, so neither the location check nor a repetition rule is ported",
    );
    assert!(
        analyze("UNDROP SCHEMA no_such_ds", &catalog()).is_ok(),
        "`UNDROP SCHEMA zz_no_such_ds` answers `Not found: Dataset \
         bigquerytest-503519:zz_no_such_ds` even under IF NOT EXISTS (dry runs 2026-09-16 and \
         2026-09-17), and `UNDROP SCHEMA sq_scratch` over a live dataset is accepted. Smallquery \
         keeps no tombstone for a dropped dataset, so the frontend resolves the statement and \
         smallquery-engine decides",
    );
}

#[test]
fn an_undrop_snapshot_is_read_for_constness_without_the_tail_a_table_snapshot_carries() {
    for (sql, sentence) in [
        (
            "UNDROP SCHEMA ds FOR SYSTEM_TIME AS OF (SELECT CURRENT_TIMESTAMP())",
            "Expected constant expression but found unsupported statement or clause",
        ),
        (
            "UNDROP SCHEMA ds FOR SYSTEM_TIME AS OF \
             IF(TRUE,CURRENT_TIMESTAMP(),TIMESTAMP_SECONDS(CAST(RAND() AS INT64)))",
            "Found unsupported function call 'RAND'",
        ),
    ] {
        assert_eq!(
            reply(sql),
            sentence,
            "{sql}: dry runs 2026-09-17 over `sq_scratch`. The sentence carries no tail, where \
             the same snapshot over a table appends `; failed to evaluate 'FOR SYSTEM_TIME AS \
             OF' expression for table 't'`",
        );
        assert_eq!(err(sql).span(), None, "{sql}");
    }
    for (sql, sentence) in [
        (
            "UNDROP SCHEMA ds FOR SYSTEM_TIME AS OF RAND()",
            "FOR SYSTEM_TIME AS OF must be of type TIMESTAMP but was of type FLOAT64",
        ),
        (
            "UNDROP SCHEMA ds FOR SYSTEM_TIME AS OF GENERATE_UUID()",
            "FOR SYSTEM_TIME AS OF must be of type TIMESTAMP but was of type STRING",
        ),
    ] {
        assert_eq!(
            reply(sql),
            format!("{sentence} at [1:40]"),
            "{sql}: dry runs 2026-09-17 -- a bare RAND() or GENERATE_UUID() is answered by the \
             positioned type rule, not by the constness rule the same call earns inside a \
             TIMESTAMP-typed expression, and not by the sentence a table scan answers",
        );
    }
    assert_eq!(
        reply(
            "UNDROP SCHEMA ds FOR SYSTEM_TIME AS OF (SELECT CURRENT_TIMESTAMP()) \
               OPTIONS(zz_not_an_option = 1)"
        ),
        "Unknown option: zz_not_an_option at [1:77]",
        "dry run 2026-09-17, the same statement over `sq_scratch` -> `Unknown option: \
         zz_not_an_option at [1:85]`: the constness rule lands after the option map, where the \
         snapshot's type lands before it",
    );
    assert_eq!(
        reply(
            "UNDROP SCHEMA ds FOR SYSTEM_TIME AS OF (SELECT CURRENT_TIMESTAMP()) \
               OPTIONS(use_longest_match = true)"
        ),
        "Unsupported option 'use_longest_match' in UNDROP OPTIONS",
        "dry run 2026-09-17, the same statement over `sq_scratch`",
    );
    assert_eq!(
        reply(
            "UNDROP SCHEMA ds FOR SYSTEM_TIME AS OF (SELECT CURRENT_TIMESTAMP()) \
               OPTIONS(location = (SELECT 'US'))"
        ),
        "Expected constant expression but found unsupported statement or clause; failed to set \
         'location' in OPTIONS()",
        "dry run 2026-09-17, the same statement over `sq_scratch` -- an option value's constness \
         is read before the snapshot's",
    );
}

#[test]
fn a_connection_type_value_is_not_checked_because_its_set_is_not_measured() {
    accepted("CREATE CONNECTION `us.c` OPTIONS(connection_type = 'NOT_A_TYPE')");
    assert_eq!(
        reply("CREATE CONNECTION zz_bare_conn OPTIONS(connection_type = 'NOT_A_TYPE')"),
        "connection name \"zz_bare_conn\" cannot be resolved: cannot determine project name or \
         location.",
        "dry run 2026-09-17, the same statement: the name refusal outranks `Unsupported \
         connection type: NOT_A_TYPE`, which `CREATE CONNECTION `us.zz_conn_probe` \
         OPTIONS(connection_type = 'NOT_A_TYPE')` answers (dry run 2026-09-16). The accepted \
         values are not enumerated anywhere this run could measure, so the check is not ported \
         and a bogus type resolves",
    );
}

#[test]
fn an_external_source_is_never_validated_because_reaching_one_leaves_the_language() {
    accepted("CREATE EXTERNAL SCHEMA es OPTIONS(external_source = 'x')");
    accepted(
        "CREATE EXTERNAL SCHEMA es OPTIONS(external_source = \
         'google-cloudspanner:/projects/p/instances/i/databases/d')",
    );
    assert!(
        analyze(
            "CREATE EXTERNAL SCHEMA IF NOT EXISTS es OPTIONS(external_source = \
             'google-cloudspanner:/projects/p/instances/i/databases/d')",
            &catalog(),
        )
        .is_ok(),
        "`x does not contain a valid external source.` and `google-cloudspanner:x does not \
         contain a valid external source.` are the service's answers to a malformed source, and \
         a well-formed one answers `Error accessing Cloud Spanner. Invalid CreateSession \
         request.` -- a live-dependency reply, not a language verdict. Neither is ported. The \
         one green CREATE EXTERNAL SCHEMA this run reached is `CREATE EXTERNAL SCHEMA IF NOT \
         EXISTS sq_scratch OPTIONS(external_source = 'google-cloudspanner:/projects/\
         bigquerytest-503519/instances/i/databases/d')`, accepted outright on 2026-09-17: the \
         guard settles the statement before the source is contacted",
    );
}

#[test]
fn a_public_or_private_external_schema_is_refused_at_the_statement() {
    for sql in [
        "CREATE PUBLIC EXTERNAL SCHEMA es OPTIONS(external_source = 'x')",
        "CREATE PRIVATE EXTERNAL SCHEMA es OPTIONS(external_source = 'x')",
    ] {
        assert_eq!(
            reply(sql),
            "CREATE EXTERNAL SCHEMA with PUBLIC or PRIVATE modifiers is not supported at [1:1]",
            "{sql}: dry run 2026-09-17, `CREATE PUBLIC EXTERNAL SCHEMA zz_ext_probe \
             OPTIONS(external_source = '...')`",
        );
    }
}

#[test]
fn a_temporary_external_schema_is_refused_after_its_option_map_and_before_its_requirement() {
    for sql in [
        "CREATE TEMP EXTERNAL SCHEMA es OPTIONS(external_source = 'x')",
        "CREATE TEMPORARY EXTERNAL SCHEMA es OPTIONS(external_source = 'x')",
        "CREATE TEMP EXTERNAL SCHEMA es OPTIONS(description = 'x')",
        "CREATE TEMP EXTERNAL SCHEMA es OPTIONS(external_source = 'a', external_source = 'b')",
        "CREATE TEMP EXTERNAL SCHEMA es OPTIONS(use_longest_match = true)",
    ] {
        assert_eq!(
            reply(sql),
            "CREATE TEMP EXTERNAL SCHEMA is unsupported",
            "{sql}: dry runs 2026-09-17 on the same five spellings over `zz_ext_probe`. \
             TEMPORARY answers the sentence TEMP is written in, and the refusal outranks \
             `CREATE EXTERNAL SCHEMA requires the option: external_source`, the repeated-name \
             rule and the use_longest_match refusal alike",
        );
        assert_eq!(err(sql).span(), None, "{sql}");
    }
    assert_eq!(
        reply("CREATE TEMP EXTERNAL SCHEMA es OPTIONS(zz_not_an_option = 1)"),
        "Unknown option: zz_not_an_option at [1:40]",
        "dry run 2026-09-17, `CREATE TEMP EXTERNAL SCHEMA zz_ext_probe OPTIONS(zz_not_an_option \
         = 1)` -> `Unknown option: zz_not_an_option at [1:50]`: the option map outranks the TEMP \
         refusal, where the PUBLIC and PRIVATE refusal outranks the option map",
    );
    assert_eq!(
        reply("CREATE TEMP EXTERNAL SCHEMA `a.b.c` OPTIONS(external_source = 'x')"),
        "Invalid project ID 'a.b'. Project IDs must contain 6-63 lowercase letters, digits, or \
         dashes. Some project IDs also include domain name separated by a colon. IDs must start \
         with a letter and may not end with a dash.",
        "dry run 2026-09-17, the same statement: the project shape outranks the TEMP refusal",
    );
    assert_eq!(
        reply("CREATE OR REPLACE TEMP EXTERNAL SCHEMA es OPTIONS(external_source = 'x')"),
        "OR REPLACE is not allowed with CREATE EXTERNAL SCHEMA. at [1:1]",
        "dry run 2026-09-17, the same statement",
    );
}

#[test]
fn each_statement_builds_the_node_upstream_names() {
    assert_eq!(
        resolved("CREATE CONNECTION `us.c` OPTIONS(connection_type = 'CLOUD_RESOURCE')")
            .lines()
            .next(),
        Some("CreateConnectionStmt"),
    );
    assert_eq!(
        resolved("CREATE EXTERNAL SCHEMA es OPTIONS(external_source = 'x')")
            .lines()
            .next(),
        Some("CreateExternalSchemaStmt"),
    );
    assert_eq!(
        resolved("UNDROP SCHEMA ds").lines().next(),
        Some("UndropStmt SCHEMA"),
    );
}

fn requested(sql: &str) -> Result<(), bigquerysql::Error> {
    let stmt = bigquerysql::parse(sql).expect("the probe parses");
    bigquerysql::analyze_request_statement(
        bigquerysql::ParsedIn::new(&stmt, sql),
        &catalog(),
        &bigquerysql::AnalyzeOptions::default(),
    )
    .map(drop)
}

#[test]
fn a_request_reads_the_schema_location_before_it_analyzes_the_statement() {
    for (sql, reply) in [
        (
            "  CREATE SCHEMA sq_zz_s OPTIONS(location='nowhere')",
            "Invalid location 'nowhere' at [1:3]",
        ),
        (
            "CREATE SCHEMA `bad name!` OPTIONS(location='nowhere')",
            "Invalid location 'nowhere' at [1:1]",
        ),
        (
            "CREATE SCHEMA sq_zz_s OPTIONS(location='nowhere', description=1)",
            "Invalid location 'nowhere' at [1:1]",
        ),
        (
            "CREATE SCHEMA sq_zz_s OPTIONS(location=zz_ident, description=1)",
            "Unrecognized name: zz_ident; failed to set 'location' in OPTIONS() at [1:40]",
        ),
        (
            "CREATE SCHEMA sq_zz_s OPTIONS(location = CONCAT(US, 'x'))",
            "Unrecognized name: US; failed to set 'location' in OPTIONS() at [1:49]",
        ),
    ] {
        assert_eq!(
            requested(sql).expect_err(sql).bigquery_string(),
            reply,
            "`{sql}` against bigquerytest-503519 by dry run on 2026-09-27"
        );
    }
    for sql in [
        "CREATE SCHEMA sq_zz_s OPTIONS(location=NULL)",
        "CREATE SCHEMA sq_zz_s OPTIONS(location='Us')",
        "CREATE SCHEMA sq_zz_s OPTIONS(location='northamerica-south1')",
    ] {
        requested(sql).unwrap_or_else(|e| panic!("`{sql}` is accepted outright: {e:?}"));
    }
    for sql in [
        "CREATE SCHEMA sq_zz_s OPTIONS(location=LOWER('US'))",
        "CREATE SCHEMA sq_zz_s OPTIONS(location=UPPER('us'))",
    ] {
        assert!(
            requested(sql).is_ok(),
            "BigQuery dry runs 2026-10-12 accept the case-mapped schema location in `{sql}`"
        );
    }
    assert!(
        requested("CREATE SCHEMA sq_zz_s OPTIONS(location=LOWER(COLLATE('US','und:ci')))")
            .is_err_and(|e| e.is_unsupported()),
        "BigQuery dry run 2026-10-12 accepts the collated location, which this analyzer cannot \
         fold before ordinary statement analysis"
    );
}
