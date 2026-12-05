use super::corpus::{Case, Mode, split_position};
use super::outcome::Evaluation;
use bigquerysql::ast::visit::Node;

const SYNTHETIC_OPTIONS: &[&str] = &[
    "int64_option",
    "int32_option",
    "string_option",
    "string_array_option",
    "date_option",
    "enum_option",
    "proto_option",
    "struct_option",
    "enum_array_option",
    "untyped_option",
    "string_array_allow_alter_option",
    "enum_array_allow_alter_option",
];

const SYNTHETIC_HINTS: &[&str] = &[
    "int64_hint",
    "int32_hint",
    "string_hint",
    "string_array_hint",
    "date_hint",
    "enum_hint",
    "proto_hint",
    "struct_hint",
    "enum_array_hint",
    "untyped_hint",
    "unqual_hint",
    "qual_hint",
    "must_qual_hint",
    "bad_hint",
];

pub(super) fn inapplicable(case: &Case, evaluation: &Evaluation) -> Option<String> {
    statement_kind_filter(case, evaluation)
        .or_else(|| synthetic_registry(case, evaluation))
        .or_else(|| duplicate_synthetic_option(case, evaluation))
        .or_else(|| driver_expression_column(case, evaluation))
}

/// The expression columns run_analyzer_test.cc:796-801 adds in every mode but
/// measure_expression, with their types.
const DRIVER_EXPRESSION_COLUMNS: &[(&str, &str)] = &[
    ("column_int32", "INT32"),
    ("column_KitchenSink", "PROTO<googlesql_test.KitchenSinkPB>"),
];

fn driver_expression_column(case: &Case, evaluation: &Evaluation) -> Option<String> {
    if case.mode != Mode::Expression
        || !evaluation
            .reason
            .is_some_and(super::applicability::is_a_comparison)
    {
        return None;
    }
    let (sentence, position) = split_position(&evaluation.actual);
    let written = sentence.strip_prefix("ERROR: Unrecognized name: ")?;
    let (column, ty) = DRIVER_EXPRESSION_COLUMNS
        .iter()
        .find(|(column, _)| column.eq_ignore_ascii_case(written))?;
    let position = position?;
    let writes_it_there = case.sql.match_indices(written).any(|(at, _)| {
        let at = bigquerysql::Position::in_source(&case.sql, at);
        format!("{}:{}", at.line, at.column) == position
    });
    writes_it_there.then(|| {
        format!(
            "{column} is the {ty} expression column run_analyzer_test.cc:796-801 adds to every \
             analysis but measure_expression; BigQuery offers no expression columns, and has \
             neither INT32 nor PROTO"
        )
    })
}

fn duplicate_synthetic_option(case: &Case, evaluation: &Evaluation) -> Option<String> {
    if !evaluation
        .reason
        .is_some_and(super::applicability::is_a_comparison)
        || !case.config.other_context.is_empty()
        || case.config.unreproducible_options.len() != 1
        || !case
            .config
            .unreproducible_options
            .contains("disallow_duplicate_options")
    {
        return None;
    }
    let (expected, expected_position) = split_position(&evaluation.expected);
    let duplicate = expected
        .strip_prefix("ERROR: Duplicate option specified for '")?
        .strip_suffix('\'')?;
    let (actual, actual_position) = split_position(&evaluation.actual);
    let unknown = actual.strip_prefix("ERROR: Unknown option: ")?;
    if !["a", "x", "y"].contains(&unknown) {
        return None;
    }
    let statement = bigquerysql::parse(&case.sql).ok()?;
    let matches = Node::Statement(&statement).descendants().any(|node| {
        let Node::OptionsList(options) = node else {
            return false;
        };
        let mut repeated = options
            .entries
            .iter()
            .filter(|entry| entry.name.as_str().eq_ignore_ascii_case(duplicate));
        let Some(second) = repeated.nth(1) else {
            return false;
        };
        let at = bigquerysql::Position::in_source(&case.sql, second.name.span.start);
        expected_position.as_deref() == Some(format!("{}:{}", at.line, at.column).as_str())
            && options.entries.iter().any(|entry| {
                let at = bigquerysql::Position::in_source(&case.sql, entry.name.span.start);
                entry.name.as_str() == unknown
                    && actual_position.as_deref()
                        == Some(format!("{}:{}", at.line, at.column).as_str())
            })
    });
    matches.then(|| {
        format!(
            "the driver's disallow_duplicate_option_names gate rejects the repeated {duplicate} \
             name (run_analyzer_test.cc:700-704), while BigQuery rejects synthetic option \
             {unknown} first with Unknown option (bigquerytest-503519, dry runs, 2026-11-04); \
             this is not the service's check for duplicate supported options"
        )
    })
}

/// A case's nonempty `supported_statement_kinds` narrows upstream's
/// `LanguageOptions::SupportsStatementKind` (run_analyzer_test.cc:660-679). It
/// decides a recording only through the gates it closes; every other case reads as
/// it would under the default, which supports every kind, and stays a comparison.
fn statement_kind_filter(case: &Case, evaluation: &Evaluation) -> Option<String> {
    let kinds = &case.config.supported_statement_kinds;
    if kinds.is_empty()
        || evaluation.reason.is_none()
        || !case.config.other_context.is_empty()
        || !case.config.unreproducible_options.is_empty()
    {
        return None;
    }
    let (sentence, position) = split_position(&evaluation.expected);
    if kinds.contains("ALTER_TABLE_SET_OPTIONS")
        && !kinds.contains("ALTER_TABLE")
        && sentence == "ERROR: ALTER TABLE supports only the SET OPTIONS action"
    {
        return Some(
            "the list names ALTER_TABLE_SET_OPTIONS without ALTER_TABLE, the one configuration \
             under which upstream refuses every ALTER TABLE action but SET OPTIONS \
             (resolver_alter_stmt.cc:836-838); BigQuery exposes no caller-defined statement-kind \
             allowlist"
                .into(),
        );
    }
    if !kinds.contains("ALTER_TABLE_SET_OPTIONS")
        && evaluation.expected.starts_with("AlterTableStmt\n")
        && sets_only_table_options(&case.sql)
    {
        return Some(
            "the list leaves out ALTER_TABLE_SET_OPTIONS, without which upstream records a \
             SET OPTIONS-only ALTER TABLE as an AlterTableStmt rather than the \
             AlterTableSetOptionsStmt every kind's default forms (resolver_alter_stmt.cc:818-835); \
             BigQuery exposes no caller-defined statement-kind allowlist"
                .into(),
        );
    }
    if !kinds.contains("GENERALIZED_QUERY")
        && sentence
            .strip_prefix("ERROR: Generalized query statements are not supported so pipe ")
            .is_some_and(|rest| rest.ends_with(" cannot be used"))
    {
        return Some(
            "the list leaves out GENERALIZED_QUERY, which only this driver can do; BigQuery \
             exposes no caller-defined statement-kind allowlist"
                .into(),
        );
    }
    let kind = sentence.strip_prefix("ERROR: Statement not supported: ")?;
    if position.as_deref() != Some("1:1")
        || kind.is_empty()
        || !kind.bytes().all(|byte| byte.is_ascii_alphanumeric())
        || !kind.ends_with("Stmt") && !bigquerysql::analyzes_statement_kind(kind)
    {
        return None;
    }
    Some(format!(
        "[{kind}] was disabled by this case's nonempty supported_statement_kinds list \
         (run_analyzer_test.cc:660-679); BigQuery exposes no caller-defined statement-kind \
         allowlist, so this driver rejection is not a service expectation"
    ))
}

/// BigQuery refuses a statement kind it leaves out at the statement, before it reads
/// any option, so a duplicate-option gate recorded on such a statement cannot change
/// the service's answer.
pub(super) fn statement_kind_refusal_precedes_duplicate_option_context(
    case: &Case,
    evaluation: &Evaluation,
) -> bool {
    case.config.unreproducible_options.len() == 1
        && case
            .config
            .unreproducible_options
            .contains("disallow_duplicate_options")
        && super::applicability::statement_kind_bigquery_does_not_analyze(evaluation).is_some()
}

fn sets_only_table_options(sql: &str) -> bool {
    use bigquerysql::ast::{AlterAction, AlterKind, StatementKind};
    let Ok(statement) = bigquerysql::parse(sql) else {
        return false;
    };
    let StatementKind::Alter(alter) = &statement.kind else {
        return false;
    };
    alter.kind == AlterKind::Table
        && alter
            .actions
            .actions
            .iter()
            .all(|action| matches!(action, AlterAction::SetOptions { .. }))
}

fn synthetic_registry(case: &Case, evaluation: &Evaluation) -> Option<String> {
    if !evaluation
        .reason
        .is_some_and(super::applicability::is_a_comparison)
        || !case.config.other_context.is_empty()
        || case.config.unreproducible_options.len() != 1
        || !case
            .config
            .unreproducible_options
            .contains("use_hints_allowlist")
    {
        return None;
    }
    let (sentence, position) = split_position(&evaluation.actual);
    let statement = bigquerysql::parse(&case.sql).ok()?;
    if let Some(name) = sentence.strip_prefix("ERROR: Unknown option: ") {
        if !SYNTHETIC_OPTIONS
            .iter()
            .any(|known| known.eq_ignore_ascii_case(name))
        {
            return None;
        }
        let matches_option = Node::Statement(&statement).descendants().any(|node| {
            let Node::OptionsEntry(option) = node else {
                return false;
            };
            let at = bigquerysql::Position::in_source(&case.sql, option.name.span.start);
            option.name.as_str() == name
                && position.as_deref() == Some(format!("{}:{}", at.line, at.column).as_str())
        });
        return matches_option.then(|| {
            format!(
                "{name} is registered only by GetAllowedHintsAndOptions \
                 (run_analyzer_test.cc:206-220); BigQuery dry runs reject the synthetic option \
                 names with Unknown option (bigquerytest-503519, 2026-11-03)"
            )
        });
    }
    let name = sentence
        .strip_prefix("ERROR: Unexpected identifier \"")?
        .strip_suffix('"')?;
    if position.is_some()
        || !SYNTHETIC_HINTS
            .iter()
            .any(|known| known.eq_ignore_ascii_case(name))
    {
        return None;
    }
    Node::Statement(&statement)
        .descendants()
        .any(|node| {
            let Node::Select(select) = node else {
                return false;
            };
            select
                .hint
                .as_ref()
                .is_some_and(|hint| hint.entries.iter().any(|entry| entry.name.as_str() == name))
        })
        .then(|| {
            format!(
                "{name} exercises GetAllowedHintsAndOptions' synthetic hint registry \
                 (run_analyzer_test.cc:222-244); BigQuery rejects these names with Unexpected \
                 identifier instead of applying that registry's types or qualifier policy \
                 (bigquerytest-503519, dry runs and execution, 2026-11-03)"
            )
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::analyzer::corpus::{Config, Expected, Mode};
    use crate::analyzer::outcome::Reason;

    fn case(sql: &str) -> Case {
        Case {
            file: "configuration.test".into(),
            sql: sql.into(),
            substitution: None,
            occurrence: 0,
            mode: Mode::Statement,
            config: Config::default(),
            expected: Some(Expected::Tree("recorded tree".into())),
            recorded_group: true,
        }
    }

    fn mismatch(actual: &str) -> Evaluation {
        Evaluation {
            reason: Some(Reason::NoTree),
            expected: "recorded tree".into(),
            actual: actual.into(),
        }
    }

    #[test]
    fn a_driver_expression_column_is_inapplicable_where_an_expression_names_it() {
        let expression = |sql: &str| {
            let mut case = case(sql);
            case.mode = Mode::Expression;
            case
        };
        let named = expression("coLUMN_int32 = 10");
        let refusal = mismatch("ERROR: Unrecognized name: coLUMN_int32 [at 1:1]");
        assert!(inapplicable(&named, &refusal).is_some());
        for actual in [
            "ERROR: Unrecognized name: coLUMN_int32 [at 1:2]",
            "ERROR: Unrecognized name: coLUMN_int32",
            "ERROR: Unrecognized name: column_int64 [at 1:1]",
            "ERROR: Unrecognized name: column_int3 [at 1:1]",
            "ERROR: Cannot access field xyz on a value with type INT32 [at 1:14]",
        ] {
            assert!(
                inapplicable(&named, &mismatch(actual)).is_none(),
                "{actual}"
            );
        }
        let nested = expression("(select count(*) from UNNEST(column_KitchenSink.repeated_date))");
        let kitchen_sink = mismatch("ERROR: Unrecognized name: column_KitchenSink [at 1:30]");
        assert!(inapplicable(&nested, &kitchen_sink).is_some());
        let mut statement = named.clone();
        statement.mode = Mode::Statement;
        assert!(inapplicable(&statement, &refusal).is_none());
        let resolved = Evaluation {
            reason: None,
            ..refusal
        };
        assert!(inapplicable(&named, &resolved).is_none());
    }

    #[test]
    fn the_statement_filter_discards_only_the_gates_the_list_closes() {
        let mut case = case("ALTER SCHEMA s SET OPTIONS (description='ok')");
        case.config.supported_statement_kinds = ["ALTER_TABLE_SET_OPTIONS".to_string()]
            .into_iter()
            .collect();
        let mut evaluation = Evaluation {
            reason: Some(Reason::NoError),
            expected: "ERROR: Statement not supported: AlterSchemaStatement [at 1:1]".into(),
            actual: "(resolved successfully)".into(),
        };
        let discarded = |case: &Case, expected: &str, evaluation: &mut Evaluation| {
            evaluation.expected = expected.into();
            inapplicable(case, evaluation).is_some()
        };
        for expected in [
            "ERROR: Statement not supported: AlterSchemaStatement [at 1:1]",
            "ERROR: Statement not supported: AlterApproxViewStmt [at 1:1]",
            "ERROR: Statement not supported: AlterDatabaseStmt [at 1:1]",
            "ERROR: ALTER TABLE supports only the SET OPTIONS action [at 1:1]",
            "ERROR: Generalized query statements are not supported so pipe FORK cannot be used \
             [at 2:1]",
        ] {
            assert!(discarded(&case, expected, &mut evaluation), "{expected}");
        }
        for expected in [
            "AlterSchemaStmt",
            "AlterTableSetOptionsStmt(name_path=a.T)",
            "AlterTableStmt\n+-name_path=a.T",
            "ERROR: Unknown option: x [at 1:28]",
            "ERROR: Statement not supported: AlterSchemaStatement [at 1:2]",
            "ERROR: Statement not supported: AlterDatabaseStatement [at 1:1]",
            "ERROR: Statement not supported: AlterApproxViewStatement [at 1:1]",
            "ERROR: Statement not supported: ImportStatement [at 1:1]",
            "ERROR: Statement not supported: ParameterAssignment [at 1:1]",
            "ERROR: Pipe FORK not supported [at 2:1]",
        ] {
            assert!(!discarded(&case, expected, &mut evaluation), "{expected}");
        }
        case.config
            .supported_statement_kinds
            .insert("ALTER_TABLE".into());
        assert!(!discarded(
            &case,
            "ERROR: ALTER TABLE supports only the SET OPTIONS action [at 1:1]",
            &mut evaluation,
        ));
        let mut alter_table = case.clone();
        alter_table.config.supported_statement_kinds = ["ALTER_TABLE".to_string()].into();
        let tree = "AlterTableStmt\n+-name_path=a.T";
        for sql in [
            "ALTER TABLE a.T SET OPTIONS ()",
            "ALTER TABLE a.T SET OPTIONS (a = 1), SET OPTIONS (b = 2)",
        ] {
            alter_table.sql = sql.into();
            assert!(discarded(&alter_table, tree, &mut evaluation), "{sql}");
        }
        for sql in [
            "ALTER TABLE a.T ADD COLUMN c INT64, SET OPTIONS (a = 1)",
            "ALTER VIEW a.T SET OPTIONS ()",
        ] {
            alter_table.sql = sql.into();
            assert!(!discarded(&alter_table, tree, &mut evaluation), "{sql}");
        }
        alter_table.sql = "ALTER TABLE a.T SET OPTIONS ()".into();
        alter_table
            .config
            .supported_statement_kinds
            .insert("ALTER_TABLE_SET_OPTIONS".into());
        assert!(!discarded(&alter_table, tree, &mut evaluation));
        case.config
            .supported_statement_kinds
            .insert("GENERALIZED_QUERY".into());
        assert!(!discarded(
            &case,
            "ERROR: Generalized query statements are not supported so pipe FORK cannot be used \
             [at 2:1]",
            &mut evaluation,
        ));
        let gate = "ERROR: Statement not supported: AlterSchemaStatement [at 1:1]";
        assert!(discarded(&case, gate, &mut evaluation));
        evaluation.reason = None;
        assert!(!discarded(&case, gate, &mut evaluation));
        evaluation.reason = Some(Reason::NoError);
        case.config.other_context.insert("default_timezone");
        assert!(!discarded(&case, gate, &mut evaluation));
        case.config.other_context.clear();
        case.config
            .unreproducible_options
            .insert("disallow_duplicate_options");
        assert!(!discarded(&case, gate, &mut evaluation));
        case.config.unreproducible_options.clear();
        assert!(discarded(&case, gate, &mut evaluation));
        case.config.supported_statement_kinds.clear();
        assert!(!discarded(&case, gate, &mut evaluation));
    }

    #[test]
    fn a_refused_statement_kind_outranks_only_the_duplicate_option_context() {
        let mut case = case("ALTER SEQUENCE foo SET OPTIONS(x=1, x=5)");
        case.config
            .unreproducible_options
            .insert("disallow_duplicate_options");
        let mut evaluation =
            mismatch("ERROR: Statement not supported: AlterSequenceStatement [at 1:1]");
        evaluation.reason = Some(Reason::WrongError);
        assert!(statement_kind_refusal_precedes_duplicate_option_context(
            &case,
            &evaluation
        ));
        for actual in [
            "ERROR: Statement not supported: AlterTableStatement [at 1:1]",
            "ERROR: Duplicate option specified for 'x' [at 1:37]",
            "ERROR: Statement not supported: AlterSequenceStatement",
        ] {
            let changed = mismatch(actual);
            assert!(
                !statement_kind_refusal_precedes_duplicate_option_context(&case, &changed),
                "{actual}"
            );
        }
        case.config
            .unreproducible_options
            .insert("error_message_mode");
        assert!(!statement_kind_refusal_precedes_duplicate_option_context(
            &case,
            &evaluation
        ));
    }

    #[test]
    fn synthetic_options_require_the_registry_and_the_exact_rejected_option() {
        let mut case = case("CREATE TABLE t (x INT64) OPTIONS (string_option='x')");
        case.config
            .unreproducible_options
            .insert("use_hints_allowlist");
        let rejection = mismatch("ERROR: Unknown option: string_option [at 1:35]");
        assert!(inapplicable(&case, &rejection).is_some());
        for actual in [
            "ERROR: Unknown option: string_option [at 1:36]",
            "ERROR: Unknown option: description [at 1:35]",
            "ERROR: Unknown option: int64_option [at 1:35]",
            "ERROR: Unrecognized name: missing [at 1:35]",
        ] {
            assert!(inapplicable(&case, &mismatch(actual)).is_none(), "{actual}");
        }
        case.config
            .unreproducible_options
            .insert("prune_unused_columns");
        assert!(inapplicable(&case, &rejection).is_none());
        case.config.unreproducible_options.clear();
        assert!(inapplicable(&case, &rejection).is_none());
    }

    #[test]
    fn synthetic_hints_require_a_hint_entry_and_the_service_refusal() {
        let mut case = case("SELECT @{qual.int32_hint='abc'} 1");
        case.config
            .unreproducible_options
            .insert("use_hints_allowlist");
        let rejection = mismatch("ERROR: Unexpected identifier \"int32_hint\"");
        assert!(inapplicable(&case, &rejection).is_some());
        for actual in [
            "ERROR: Unexpected identifier \"int32_hint\" [at 1:15]",
            "ERROR: Unexpected identifier \"string_hint\"",
            "ERROR: Unexpected identifier \"force_index\"",
            "ERROR: Unrecognized name: missing [at 1:33]",
        ] {
            assert!(inapplicable(&case, &mismatch(actual)).is_none(), "{actual}");
        }
        case.sql = "SELECT 'int32_hint'".into();
        assert!(inapplicable(&case, &rejection).is_none());
        case.sql = "SELECT 1 /* @{int32_hint=1} */".into();
        assert!(inapplicable(&case, &rejection).is_none());
        case.sql = "SELECT ABS(-3) @{int32_hint=1}".into();
        assert!(inapplicable(&case, &rejection).is_none());
    }

    #[test]
    fn a_duplicate_synthetic_option_requires_both_recorded_and_service_positions() {
        let mut case = case("create table T (a int64) options (a=1,a=2)");
        case.config
            .unreproducible_options
            .insert("disallow_duplicate_options");
        let mut evaluation = mismatch("ERROR: Unknown option: a [at 1:35]");
        evaluation.expected = "ERROR: Duplicate option specified for 'a' [at 1:39]".into();
        assert!(inapplicable(&case, &evaluation).is_some());
        for actual in [
            "ERROR: Unknown option: a [at 1:34]",
            "ERROR: Unknown option: x [at 1:35]",
            "ERROR: Unknown option: description [at 1:35]",
            "ERROR: Unrecognized name: missing [at 1:35]",
        ] {
            let changed = Evaluation {
                reason: evaluation.reason,
                expected: evaluation.expected.clone(),
                actual: actual.into(),
            };
            assert!(inapplicable(&case, &changed).is_none(), "{actual}");
        }
        for expected in [
            "ERROR: Duplicate option specified for 'a' [at 1:35]",
            "ERROR: Duplicate option specified for 'x' [at 1:39]",
            "CreateTableStmt",
        ] {
            let changed = Evaluation {
                reason: evaluation.reason,
                expected: expected.into(),
                actual: evaluation.actual.clone(),
            };
            assert!(inapplicable(&case, &changed).is_none(), "{expected}");
        }
        case.config.unreproducible_options.clear();
        assert!(inapplicable(&case, &evaluation).is_none());
    }

    #[test]
    fn synthetic_option_validation_can_precede_a_different_duplicate() {
        let mut case = case("CREATE VIEW t OPTIONS(x=5, y='abc', y=7) AS SELECT 1 AS x");
        case.config
            .unreproducible_options
            .insert("disallow_duplicate_options");
        let mut evaluation = mismatch("ERROR: Unknown option: x [at 1:23]");
        evaluation.expected = "ERROR: Duplicate option specified for 'y' [at 1:37]".into();
        assert!(inapplicable(&case, &evaluation).is_some());
        case.config.other_context.insert("default_timezone");
        assert!(inapplicable(&case, &evaluation).is_none());
        case.config.other_context.clear();
        case.config
            .unreproducible_options
            .insert("use_hints_allowlist");
        assert!(inapplicable(&case, &evaluation).is_none());
    }

    #[test]
    fn supported_duplicate_options_are_still_measured_against_bigquery() {
        let mut case = case("CREATE TABLE t (x INT64) OPTIONS(description='a',description='b')");
        case.config
            .unreproducible_options
            .insert("disallow_duplicate_options");
        let mut evaluation = mismatch("ERROR: Unknown option: description [at 1:34]");
        evaluation.expected =
            "ERROR: Duplicate option specified for 'description' [at 1:62]".into();
        assert!(inapplicable(&case, &evaluation).is_none());
        evaluation.actual =
            "ERROR: 'description' is specified more than once in table OPTIONS".into();
        assert!(inapplicable(&case, &evaluation).is_none());
    }
}
