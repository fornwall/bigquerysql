use std::collections::BTreeSet;
use std::path::Path;

use crate::feature::LanguageFeature;

use crate::analyzer::ddl_pseudo_columns;

use crate::corpus::format::{
    CaseSettings, RawCase, alternation_group_substitutions, expected_from_lines,
    is_alternation_group_header, next_alternation_group, read_cases, test_files,
};
pub use crate::corpus::format::{Expected, SECTION_SEPARATOR, escape_one_line, split_position};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Mode {
    #[default]
    Statement,
    Expression,
    Type,
    MeasureExpression,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ProductMode {
    #[default]
    Internal,
    External,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ParameterMode {
    #[default]
    Named,
    Positional,
    None,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Config {
    pub features: BTreeSet<LanguageFeature>,
    pub unmodelled_features: BTreeSet<String>,
    pub product_mode: ProductMode,
    pub parameter_mode: ParameterMode,
    pub positional_parameter_types: Vec<bigquerysql::Type>,
    pub allow_undeclared_parameters: bool,
    pub ddl_pseudo_column_mode: ddl_pseudo_columns::Mode,
    pub shared_column_id_sequence: bool,
    pub use_database: String,
    pub prepares_database: bool,
    pub parse_multiple: bool,
    pub statement_context_is_module: bool,
    pub generic_entity_types: BTreeSet<String>,
    pub supported_statement_kinds: BTreeSet<String>,
    pub other_context: BTreeSet<&'static str>,
    pub unreproducible_options: BTreeSet<&'static str>,
    pub unrecognized_directives: BTreeSet<String>,
}

impl Default for Config {
    fn default() -> Self {
        let mut config = Config {
            features: BTreeSet::new(),
            unmodelled_features: BTreeSet::new(),
            product_mode: ProductMode::Internal,
            parameter_mode: ParameterMode::Named,
            positional_parameter_types: Vec::new(),
            allow_undeclared_parameters: false,
            ddl_pseudo_column_mode: ddl_pseudo_columns::Mode::default(),
            shared_column_id_sequence: false,
            use_database: "SampleCatalog".to_string(),
            prepares_database: false,
            parse_multiple: false,
            statement_context_is_module: false,
            generic_entity_types: BTreeSet::new(),
            supported_statement_kinds: BTreeSet::new(),
            other_context: BTreeSet::new(),
            unreproducible_options: BTreeSet::new(),
            unrecognized_directives: BTreeSet::new(),
        };
        config.set_language_features("MAXIMUM");
        config
    }
}

impl Config {
    fn set_language_features(&mut self, value: &str) {
        crate::corpus::format::set_language_features(
            value,
            &mut self.features,
            &mut self.unmodelled_features,
        );
    }
}

#[derive(Debug, Clone)]
pub struct Case {
    pub file: String,
    pub sql: String,
    pub substitution: Option<String>,
    pub occurrence: usize,
    pub mode: Mode,
    pub config: Config,
    pub expected: Option<Expected>,
    pub recorded_group: bool,
}

impl Case {
    pub fn key(&self) -> String {
        crate::corpus::format::case_key(
            &self.file,
            &self.sql,
            self.substitution.as_deref(),
            self.occurrence,
        )
    }
}

pub fn read(dir: &Path) -> Vec<Case> {
    let mut cases = Vec::new();
    for path in test_files(dir) {
        let name = crate::corpus::format::file_name(&path);
        let text = std::fs::read_to_string(&path)
            .unwrap_or_else(|e| panic!("{name} is not readable as UTF-8: {e}"));
        cases.extend(parse_file(&name, &text));
    }
    cases
}

fn parse_file(file: &str, text: &str) -> Vec<Case> {
    read_cases(
        text,
        OutputGroups::parse,
        |groups: &OutputGroups, raw: RawCase<Settings>| Case {
            file: file.to_string(),
            sql: raw.sql,
            mode: raw.settings.mode,
            expected: if raw.settings.config.parse_multiple || raw.settings.mode == Mode::Type {
                groups.lookup_sequence(raw.substitution.as_deref())
            } else {
                groups.lookup(raw.substitution.as_deref())
            },
            config: raw.settings.config,
            recorded_group: groups.knows(raw.substitution.as_deref()),
            substitution: raw.substitution,
            occurrence: raw.occurrence,
        },
    )
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
struct Settings {
    mode: Mode,
    config: Config,
}

impl CaseSettings for Settings {
    fn apply(&mut self, name: &str, value: &str) {
        match name {
            "mode" => {
                self.mode = match value {
                    "" | "statement" => Mode::Statement,
                    "expression" => Mode::Expression,
                    "measure_expression" => Mode::MeasureExpression,
                    "type" => Mode::Type,
                    other => panic!(
                        "[mode={other}] is a root `run_analyzer_test.cc` does not dispatch on; \
                         give it a `Mode` variant and an `analyze_case` arm rather than letting \
                         it be judged as a statement",
                    ),
                };
            }
            "language_features" => self.config.set_language_features(value),
            "prune_unused_columns" => {}
            "no_prune_unused_columns" => {
                self.config
                    .unreproducible_options
                    .insert("prune_unused_columns");
            }
            "use_shared_column_id_sequence_number" => {
                self.config.shared_column_id_sequence = true;
            }
            "use_database" => self.config.use_database = value.to_string(),
            "prepare_database" => self.config.prepares_database = true,
            "parse_multiple" => self.config.parse_multiple = true,
            "no_parse_multiple" => self.config.parse_multiple = false,
            "product_mode" => {
                self.config.product_mode = match value {
                    "external" => ProductMode::External,
                    "internal" => ProductMode::Internal,
                    _ => self.config.product_mode,
                };
            }
            "parameter_mode" => {
                self.config.parameter_mode = match value {
                    "named" => ParameterMode::Named,
                    "positional" => ParameterMode::Positional,
                    "none" => ParameterMode::None,
                    other => panic!(
                        "[parameter_mode={other}] is a mode `AnalyzerOptions::set_parameter_mode` \
                         does not have; give it a `ParameterMode` variant and an `options_for` arm \
                         rather than letting the case be judged under the named mode",
                    ),
                };
            }
            "statement_context" => {
                if !value.is_empty() && !value.eq_ignore_ascii_case("default") {
                    self.config.statement_context_is_module = true;
                }
            }
            "in_scope_expression_column_name" | "in_scope_expression_column_type" => {
                self.config
                    .other_context
                    .insert("in_scope_expression_column");
            }
            "positional_parameter_types" => {
                match crate::reference::parameters::positional_types(value) {
                    Some(types) => self.config.positional_parameter_types = types,
                    None => {
                        self.config
                            .other_context
                            .insert("positional query parameters");
                    }
                }
            }
            "allow_undeclared_parameters" => {
                self.config.allow_undeclared_parameters = true;
            }
            "supported_statement_kinds" => {
                self.config.supported_statement_kinds = value
                    .split(',')
                    .map(str::trim)
                    .filter(|kind| !kind.is_empty())
                    .map(str::to_string)
                    .collect();
            }
            "supported_generic_entity_types" | "supported_generic_sub_entity_types" => {
                self.config.generic_entity_types.extend(
                    value
                        .split(',')
                        .map(str::trim)
                        .filter(|name| !name.is_empty())
                        .map(str::to_string),
                );
            }
            "default_timezone" => {
                self.config.other_context.insert("default_timezone");
            }
            "coerced_query_output_types" => {
                if value.is_empty() {
                    self.config
                        .other_context
                        .remove("coerced_query_output_types");
                } else {
                    self.config
                        .other_context
                        .insert("coerced_query_output_types");
                }
            }
            "default_table_for_subpipeline_stmt" => {
                self.config
                    .other_context
                    .insert("default table for subpipeline");
            }

            "parse_location_record_type" => {
                if !value.is_empty() && !value.eq_ignore_ascii_case("PARSE_LOCATION_RECORD_NONE") {
                    self.config
                        .unreproducible_options
                        .insert("parse_location_record_type");
                }
            }
            "create_new_column_for_each_projected_output" => {
                self.config
                    .unreproducible_options
                    .insert("create_new_column_for_each_projected_output");
            }
            "no_create_new_column_for_each_projected_output" => {}
            "no_preserve_column_aliases" => {
                self.config
                    .unreproducible_options
                    .insert("preserve_column_aliases");
            }
            "preserve_column_aliases" => {}
            "preserve_unnecessary_cast" => {
                self.config
                    .unreproducible_options
                    .insert("preserve_unnecessary_cast");
            }
            "no_preserve_unnecessary_cast" => {}
            "enable_sample_annotation" => {
                self.config
                    .unreproducible_options
                    .insert("enable_sample_annotation");
            }
            "use_constant_evaluator" => {
                self.config
                    .unreproducible_options
                    .insert("use_constant_evaluator");
            }
            "suppress_functions" => {
                if !value.is_empty() {
                    self.config
                        .unreproducible_options
                        .insert("suppress_functions");
                }
            }
            "use_hints_allowlist" => {
                self.config
                    .unreproducible_options
                    .insert("use_hints_allowlist");
            }
            "disallow_duplicate_options" => {
                self.config
                    .unreproducible_options
                    .insert("disallow_duplicate_options");
            }
            "additional_allowed_anonymization_options" => {
                self.config
                    .unreproducible_options
                    .insert("additional_allowed_anonymization_options");
            }
            "default_anon_kappa_value" => {
                self.config
                    .unreproducible_options
                    .insert("default_anon_kappa_value");
            }
            "replace_table_not_found_error_with_tvf_error_if_applicable"
            | "no_replace_table_not_found_error_with_tvf_error_if_applicable" => {
                self.config
                    .unreproducible_options
                    .insert("replace_table_not_found_error_with_tvf_error");
            }
            "allow_aggregate_standalone_expression" => {
                self.config
                    .unreproducible_options
                    .insert("allow_aggregate_standalone_expression");
            }
            "table_for_measure_expr_analysis" => {
                self.config
                    .unreproducible_options
                    .insert("measure expression analysis");
            }
            "error_message_mode" => {
                if !value.is_empty() && value != "multi_line_with_caret" {
                    self.config
                        .unreproducible_options
                        .insert("error_message_mode");
                }
            }
            "ddl_pseudo_column_mode" => match ddl_pseudo_columns::Mode::parse(value) {
                Some(mode) => self.config.ddl_pseudo_column_mode = mode,
                None => {
                    self.config
                        .unrecognized_directives
                        .insert(format!("{name}={value}"));
                }
            },
            "show_extracted_table_names" => {
                self.config
                    .unreproducible_options
                    .insert("show_extracted_table_names");
            }
            "show_table_resolution_time" => {
                self.config
                    .unreproducible_options
                    .insert("show_table_resolution_time");
            }

            "run_sqlbuilder"
            | "no_run_sqlbuilder"
            | "show_sqlbuilder_output"
            | "no_show_sqlbuilder_output"
            | "sql_builder_target_syntax_mode"
            | "sqlbuilder_target_syntax_map_mode"
            | "sqlbuilder_positional_parameter_mode" => {}
            "show_resolved_ast" | "no_show_resolved_ast" => {}
            "debug_string_linear_mode" => {
                self.config
                    .unreproducible_options
                    .insert("debug_string_linear_mode");
            }
            "no_debug_string_linear_mode" => {
                self.config
                    .unreproducible_options
                    .remove("debug_string_linear_mode");
            }
            "debug_string_use_box_glyphs" => {
                self.config
                    .unreproducible_options
                    .insert("debug_string_use_box_glyphs");
            }
            "no_debug_string_use_box_glyphs" => {
                self.config
                    .unreproducible_options
                    .remove("debug_string_use_box_glyphs");
            }
            "debug_string_omit_pipe_input_scan_field"
            | "no_debug_string_omit_pipe_input_scan_field" => {}
            "show_referenced_property_graphs" => {}
            "googlesql_idstring_allow_unicode_characters" => {
                self.config
                    .unreproducible_options
                    .insert("googlesql_idstring_allow_unicode_characters");
            }
            "show_strict_mode" => {}
            "java" | "no_java" => {}
            "run_deserializer" | "no_run_deserializer" => {}
            "test_extract_table_names" | "no_test_extract_table_names" => {}
            "enable_literal_replacement" | "no_enable_literal_replacement" => {}
            "create_table_like_not_scanned" | "privilege_restriction_table_not_scanned" => {}
            "allow_internal_error_todo_bug" => {}
            "expect_error_location" | "no_expect_error_location" => {}
            // Upstream resolved-AST validator switches; the recorded output is
            // the analysis result either way.
            "validate_column_visibility"
            | "no_validate_column_visibility"
            | "compare_column_visibility"
            | "no_compare_column_visibility" => {}
            "enabled_ast_rewrites" => {}

            other => {
                self.config
                    .unrecognized_directives
                    .insert(other.to_string());
            }
        }
    }
}

const FRAMING_TAGS: &[&str] = &[
    "[SQLBUILDER_OUTPUT]",
    "[SQLBUILDER_TARGET_SYNTAX_MODE",
    "[REWRITTEN AST]",
    "[REPLACED_LITERALS]",
    "[UNDECLARED_PARAMETERS]",
    "[DESCRIBE output]",
    "[SAME AS PREVIOUS]",
    "[googlesql.",
    "[[ REWRITER ARTIFACTS",
    "[NEWLINE ",
    "[has_graph_references=",
];

const KEPT_LEADING_TAGS: &[&str] = &["[PRE-REWRITE AST]"];

const REWRITE_ERROR_TRAILER: &str = "Rewrite ERROR: ";

fn sections(outputs: &[Vec<&str>], from: usize, to: usize) -> Vec<Option<Expected>> {
    outputs[from.min(outputs.len())..to.min(outputs.len())]
        .iter()
        .map(|section| expected_from_section(section))
        .collect()
}

#[derive(Default)]
struct OutputGroups {
    single: Option<Expected>,
    by_substitution: std::collections::HashMap<String, Expected>,
    single_sections: Vec<Option<Expected>>,
    sections_by_substitution: std::collections::HashMap<String, Vec<Option<Expected>>>,
}

impl OutputGroups {
    fn parse(outputs: &[Vec<&str>]) -> OutputGroups {
        let mut groups = OutputGroups::default();
        let Some(first) = outputs.first() else {
            return groups;
        };
        if !is_alternation_group_header(first) {
            groups.single = expected_after_any_strict_mode_section(outputs, 0);
            groups.single_sections = sections(outputs, 0, outputs.len());
            return groups;
        }

        let mut i = 0;
        while i < outputs.len() {
            let Some(subs) = alternation_group_substitutions(&outputs[i]) else {
                i += 1;
                continue;
            };

            let expected = expected_after_any_strict_mode_section(outputs, i + 1);
            let end = next_alternation_group(outputs, i + 2);
            let run = sections(outputs, i + 1, end);
            for sub in subs {
                if let Some(expected) = expected.clone() {
                    groups.by_substitution.insert(sub.clone(), expected);
                }
                groups.sections_by_substitution.insert(sub, run.clone());
            }

            i = end;
        }
        groups
    }

    fn lookup(&self, substitution: Option<&str>) -> Option<Expected> {
        match substitution {
            Some(sub) if !self.sections_by_substitution.is_empty() => {
                self.by_substitution.get(sub).cloned()
            }
            _ => self.single.clone(),
        }
    }

    fn lookup_sequence(&self, substitution: Option<&str>) -> Option<Expected> {
        let run = match substitution {
            Some(sub) if !self.sections_by_substitution.is_empty() => {
                self.sections_by_substitution.get(sub)?
            }
            _ => &self.single_sections,
        };
        let read: Option<Vec<&Expected>> = run.iter().map(Option::as_ref).collect();
        crate::corpus::format::joined_sections(&read?)
    }

    fn knows(&self, substitution: Option<&str>) -> bool {
        match substitution {
            Some(sub) if !self.sections_by_substitution.is_empty() => {
                self.sections_by_substitution.contains_key(sub)
            }
            _ => true,
        }
    }
}

const STRICT_MODE_MARKER: &str = "STRICT MODE ERROR: ";

fn is_strict_mode_section(section: &[&str]) -> bool {
    section
        .iter()
        .find(|l| !l.trim().is_empty())
        .is_some_and(|l| l.starts_with(STRICT_MODE_MARKER))
}

fn expected_after_any_strict_mode_section(outputs: &[Vec<&str>], index: usize) -> Option<Expected> {
    let section = outputs.get(index)?;
    if !is_strict_mode_section(section) {
        return expected_from_section(section);
    }
    let next = outputs.get(index + 1)?;
    if is_alternation_group_header(next) {
        return None;
    }
    expected_from_section(next)
}

fn expected_from_section(section: &[&str]) -> Option<Expected> {
    let mut lines: &[&str] = section;
    while lines.first().is_some_and(|l| {
        l.trim().is_empty() || KEPT_LEADING_TAGS.iter().any(|tag| l.starts_with(tag))
    }) {
        lines = &lines[1..];
    }
    if lines
        .first()
        .is_some_and(|l| l.starts_with(STRICT_MODE_MARKER))
    {
        return None;
    }
    if let Some(cut) = lines.iter().position(|l| {
        FRAMING_TAGS.iter().any(|tag| l.starts_with(tag)) || l.starts_with(REWRITE_ERROR_TRAILER)
    }) {
        lines = &lines[..cut];
    }
    expected_from_lines(lines)
}

#[test]
fn an_empty_statement_kind_directive_restores_the_upstream_default() {
    let mut settings = Settings::default();
    settings.apply("supported_statement_kinds", "");
    assert!(settings.config.supported_statement_kinds.is_empty());
    settings.apply(
        "supported_statement_kinds",
        "ALTER_TABLE_SET_OPTIONS, ALTER_TABLE",
    );
    assert_eq!(
        settings.config.supported_statement_kinds,
        BTreeSet::from([
            "ALTER_TABLE".to_string(),
            "ALTER_TABLE_SET_OPTIONS".to_string()
        ]),
    );
    assert!(
        settings.config.other_context.is_empty(),
        "the list is read by the gates it opens and closes, not refused as unmodelled context",
    );
    settings.apply("supported_statement_kinds", "");
    assert!(settings.config.supported_statement_kinds.is_empty());
}

#[test]
fn an_empty_output_type_directive_leaves_query_outputs_unconstrained() {
    let mut settings = Settings::default();
    settings.apply("coerced_query_output_types", "");
    assert!(settings.config.other_context.is_empty());
    settings.apply("coerced_query_output_types", "struct<string>");
    assert!(
        settings
            .config
            .other_context
            .contains("coerced_query_output_types")
    );
    settings.apply("coerced_query_output_types", "");
    assert!(settings.config.other_context.is_empty());
}

#[test]
fn the_product_and_parameter_mode_directives_are_read_by_value() {
    let read = |directive: &str| {
        let mut settings = Settings::default();
        let mut defaults = Settings::default();
        crate::corpus::format::apply_directive(directive, &mut settings, &mut defaults);
        settings.config
    };
    assert_eq!(
        read("product_mode=external").product_mode,
        ProductMode::External
    );
    assert_eq!(
        read("product_mode=internal").product_mode,
        ProductMode::Internal
    );
    assert_eq!(
        read("parameter_mode=none").parameter_mode,
        ParameterMode::None
    );
    let named = read("parameter_mode=named");
    assert_eq!(named.parameter_mode, ParameterMode::Named);
    assert!(named.other_context.is_empty());
    let positional = read("parameter_mode=positional");
    assert_eq!(positional.parameter_mode, ParameterMode::Positional);
    assert!(
        positional.other_context.is_empty(),
        "the positional mode and its parameter type declarations are represented",
    );
    assert!(!positional.allow_undeclared_parameters);
    assert!(read("allow_undeclared_parameters").allow_undeclared_parameters);
    assert!(read("allow_undeclared_parameters").other_context.is_empty());
    let declared = read("positional_parameter_types=bool,array<int32>,int64");
    assert!(declared.other_context.is_empty());
    assert_eq!(
        declared.positional_parameter_types,
        vec![
            bigquerysql::Type::Bool,
            bigquerysql::Type::Array(bigquerysql::Type::Int32.into()),
            bigquerysql::Type::Int64,
        ]
    );
}

#[test]
fn every_mode_value_upstream_dispatches_on_has_a_root_of_its_own() {
    let read = |directive: &str| {
        let mut settings = Settings::default();
        let mut defaults = Settings::default();
        crate::corpus::format::apply_directive(directive, &mut settings, &mut defaults);
        settings.mode
    };
    assert_eq!(read("mode=statement"), Mode::Statement);
    assert_eq!(read("mode="), Mode::Statement);
    assert_eq!(read("mode=expression"), Mode::Expression);
    assert_eq!(read("mode=measure_expression"), Mode::MeasureExpression);
    assert_eq!(read("mode=type"), Mode::Type);
}

#[test]
fn a_type_root_reads_the_reparse_section_run_analyzer_test_can_record() {
    let read = |text: &str| {
        parse_file("t.test", text)
            .into_iter()
            .map(|case| (case.mode, case.expected))
            .collect::<Vec<_>>()
    };
    assert_eq!(
        read("[mode=type]\nint64\n--\nINT64\n"),
        vec![(Mode::Type, Some(Expected::Tree("INT64".to_string())))],
    );
    assert_eq!(
        read("[mode=type]\nint64\n--\nINT64\n--\nFAILED reparsing type->DebugString: x\n"),
        vec![(
            Mode::Type,
            Some(Expected::Tree(format!(
                "INT64{SECTION_SEPARATOR}FAILED reparsing type->DebugString: x"
            ))),
        )],
        "HandleOneType records both the resolved type and any reparse failure; \
         the expectation must retain both sections",
    );
    assert_eq!(
        read("int64 as x\n--\nQueryStmt\n--\nCreateViewStmt\n")[0].1,
        Some(Expected::Tree("QueryStmt".to_string())),
        "a statement root without parse_multiple still takes the first section only: those \
         later sections are the SQLBuilder and rewriter outputs, not a second answer",
    );
}

#[test]
#[should_panic(expected = "run_analyzer_test.cc` does not dispatch on")]
fn a_mode_value_upstream_does_not_dispatch_on_fails_rather_than_defaulting() {
    let mut settings = Settings::default();
    let mut defaults = Settings::default();
    crate::corpus::format::apply_directive("mode=graph_expression", &mut settings, &mut defaults);
}

#[test]
fn a_negative_delta_removes_a_feature() {
    let mut config = Config::default();
    config.set_language_features("MAXIMUM");
    let some = *config
        .features
        .iter()
        .next()
        .expect("MAXIMUM enables something");
    config.set_language_features(&format!("MAXIMUM,ignored,é,-{}", some.upstream_name()));
    assert!(!config.features.contains(&some));
}

#[test]
fn a_section_is_cut_at_the_first_second_output_tag() {
    let section = vec![
        "[PRE-REWRITE AST]",
        "QueryStmt",
        "+-query=",
        "  +-SingleRowScan",
        "",
        "[SQLBUILDER_TARGET_SYNTAX_MODE standard]",
        "SELECT 1;",
    ];
    assert_eq!(
        expected_from_section(&section),
        Some(Expected::Tree(
            "QueryStmt\n+-query=\n  +-SingleRowScan".to_string()
        )),
    );

    let section = vec![
        "ERROR: Unrecognized name: abc [at 1:8]",
        "select abc",
        "       ^",
    ];
    let Some(Expected::Error {
        message, position, ..
    }) = expected_from_section(&section)
    else {
        panic!("expected an error")
    };
    assert_eq!(message, "ERROR: Unrecognized name: abc");
    assert_eq!(position.as_deref(), Some("1:8"));

    let section = vec![
        "ERROR: No matching signature for operator ||",
        "  Argument types: ARRAY<STRING>, ARRAY<INT64>",
        "  Signature: STRING || ([STRING, ...])",
        "    Argument 1: Unable to coerce type ARRAY<STRING> to expected type STRING [at 1:8]",
        "SELECT [\"abc\"] || [2]",
        "       ^",
    ];
    let Some(Expected::Error {
        line,
        message,
        position,
    }) = expected_from_section(&section)
    else {
        panic!("expected an error")
    };
    assert_eq!(line.lines().count(), 4);
    assert!(message.ends_with("to expected type STRING"), "{message}");
    assert_eq!(position.as_deref(), Some("1:8"));

    let section = vec![
        "ERROR: Expression columns in a measure expression can only be referenced \
         within an aggregate function call: int64",
        "==",
    ];
    let Some(Expected::Error {
        line,
        message,
        position,
    }) = expected_from_section(&section)
    else {
        panic!("expected an error")
    };
    assert_eq!(line.lines().count(), 1);
    assert_eq!(line, message);
    assert_eq!(position, None);

    let section = vec![
        "ERROR: Invalid table-valued function tvf_joinx [at 2:9]",
        "|> call tvf_joinx(TABLE KeyValue, INPUT TABLE)",
        "        ^",
        "Analysis of table-valued function tvf_joinx failed [at 1:24]",
        "FROM t1 JOIN t2 USING (x)",
        "                       ^",
        "Column x in USING clause not found on left side of join [at 1:24]",
        "FROM t1 JOIN t2 USING (x)",
        "                       ^",
    ];
    let Some(Expected::Error {
        line,
        message,
        position,
    }) = expected_from_section(&section)
    else {
        panic!("expected an error")
    };
    assert_eq!(
        line,
        "ERROR: Invalid table-valued function tvf_joinx [at 2:9]"
    );
    assert_eq!(message, "ERROR: Invalid table-valued function tvf_joinx");
    assert_eq!(position.as_deref(), Some("2:9"));
}

#[test]
fn the_pre_rewrite_trees_untagged_rewrite_error_trailer_is_cut() {
    let section = vec![
        "[PRE-REWRITE AST]",
        "QueryStmt",
        "+-query=",
        "  +-ProjectScan",
        "",
        "Rewrite ERROR: generic::unimplemented: The TYPEOF() operator does not support hints.",
    ];
    assert_eq!(
        expected_from_section(&section),
        Some(Expected::Tree(
            "QueryStmt\n+-query=\n  +-ProjectScan".to_string()
        )),
    );

    let section = vec![
        "[PRE-REWRITE AST]",
        "QueryStmt",
        "+-query=",
        "  +-WithScan",
        "",
        "Rewrite ERROR: generic::internal: Resolved AST validation failed: RET_CHECK failure",
        "QueryStmt",
        "+-output_column_list=",
        "| +-TUMBLE.ts_col#4 AS ts_col [TIMESTAMP]",
    ];
    assert_eq!(
        expected_from_section(&section),
        Some(Expected::Tree(
            "QueryStmt\n+-query=\n  +-WithScan".to_string()
        )),
    );

    let section = vec![
        "QueryStmt",
        "+-query=",
        "  +-Literal(type=STRING, value=\"Rewrite ERROR: x\")",
    ];
    assert!(matches!(
        expected_from_section(&section),
        Some(Expected::Tree(t)) if t.lines().count() == 3
    ));
}

#[test]
fn a_strict_mode_section_is_not_an_expectation() {
    let section = vec![
        "STRICT MODE ERROR: Alias key cannot be used without a qualifier in strict name \
         resolution mode [at 1:8]",
        "select key from KeyValue",
        "       ^",
    ];
    assert_eq!(expected_from_section(&section), None);

    let section = vec![
        "ERROR: Column name value is ambiguous [at 1:8]",
        "select value from KeyValue kv1, KeyValue kv2",
        "       ^",
    ];
    let Some(Expected::Error { message, .. }) = expected_from_section(&section) else {
        panic!("expected an error")
    };
    assert_eq!(message, "ERROR: Column name value is ambiguous");
}

#[test]
fn the_answer_under_a_strict_mode_section_is_read_rather_than_dropped() {
    let strict = vec![
        "STRICT MODE ERROR: Alias key cannot be used without a qualifier in strict name \
         resolution mode [at 1:20]",
        "select kv, kv.key, key, x from KeyValue kv",
        "                   ^",
    ];

    let outputs = vec![
        strict.clone(),
        vec![
            "ERROR: Unrecognized name: x [at 1:25]",
            "select kv, kv.key, key, x from KeyValue kv",
            "                        ^",
        ],
    ];
    let groups = OutputGroups::parse(&outputs);
    let Some(Expected::Error {
        message, position, ..
    }) = groups.lookup(None)
    else {
        panic!("expected the default mode's error")
    };
    assert_eq!(message, "ERROR: Unrecognized name: x");
    assert_eq!(position.as_deref(), Some("1:25"));

    let outputs = vec![
        strict.clone(),
        vec!["QueryStmt", "+-query=", "  +-ProjectScan"],
    ];
    assert_eq!(
        OutputGroups::parse(&outputs).lookup(None),
        Some(Expected::Tree(
            "QueryStmt\n+-query=\n  +-ProjectScan".to_string()
        )),
    );

    assert_eq!(
        OutputGroups::parse(std::slice::from_ref(&strict)).lookup(None),
        None
    );

    let outputs = vec![
        vec!["ALTERNATION GROUP: as struct"],
        strict.clone(),
        vec!["ALTERNATION GROUP: <empty>"],
        vec![],
    ];
    let groups = OutputGroups::parse(&outputs);
    assert!(groups.knows(Some("as struct")));
    assert!(groups.knows(Some("")));
    assert!(!groups.knows(Some("missing")));
    assert_eq!(groups.lookup(Some("as struct")), None);
    assert_eq!(groups.lookup(Some("<empty>")), None);

    let outputs = vec![
        vec!["ALTERNATION GROUP: key"],
        strict.clone(),
        vec!["ERROR: Column name key is ambiguous [at 2:8]"],
        vec!["ALTERNATION GROUP: q1.key"],
        strict,
        vec!["ERROR: Name key is ambiguous inside q1 [at 2:11]"],
    ];
    let groups = OutputGroups::parse(&outputs);
    let Some(Expected::Error { message, .. }) = groups.lookup(Some("key")) else {
        panic!("expected the first group's default-mode error")
    };
    assert_eq!(message, "ERROR: Column name key is ambiguous");
    let Some(Expected::Error { message, .. }) = groups.lookup(Some("q1.key")) else {
        panic!("expected the second group's default-mode error")
    };
    assert_eq!(message, "ERROR: Name key is ambiguous inside q1");
}

#[test]
fn a_parse_multiple_recording_is_every_section_of_its_group() {
    fn tree(n: &str) -> Vec<&str> {
        vec![n, "+-query="]
    }
    let joined = |parts: &[&str]| Some(Expected::Tree(parts.join(SECTION_SEPARATOR)));

    let outputs = vec![tree("QueryStmt"), tree("CreateViewStmt")];
    let groups = OutputGroups::parse(&outputs);
    assert_eq!(
        groups.lookup_sequence(None),
        joined(&["QueryStmt\n+-query=", "CreateViewStmt\n+-query="]),
    );
    assert_eq!(
        groups.lookup(None),
        Some(Expected::Tree("QueryStmt\n+-query=".to_string())),
    );

    let outputs = vec![
        tree("QueryStmt"),
        vec!["ERROR: Table not found: t [at 2:15]"],
    ];
    assert_eq!(
        OutputGroups::parse(&outputs).lookup_sequence(None),
        joined(&["QueryStmt\n+-query=", "ERROR: Table not found: t [at 2:15]"]),
    );

    let outputs = vec![vec!["ERROR: Unrecognized name: xyz [at 1:8]"]];
    assert!(matches!(
        OutputGroups::parse(&outputs).lookup_sequence(None),
        Some(Expected::Error { .. }),
    ));

    let outputs = vec![
        vec!["ALTERNATION GROUP: <empty>"],
        tree("QueryStmt"),
        tree("CreateViewStmt"),
        vec!["ALTERNATION GROUP: materialized"],
        tree("QueryStmt"),
        tree("CreateMaterializedViewStmt"),
    ];
    let groups = OutputGroups::parse(&outputs);
    assert_eq!(
        groups.lookup_sequence(Some("")),
        joined(&["QueryStmt\n+-query=", "CreateViewStmt\n+-query="]),
    );
    assert_eq!(
        groups.lookup_sequence(Some("materialized")),
        joined(&[
            "QueryStmt\n+-query=",
            "CreateMaterializedViewStmt\n+-query="
        ]),
    );

    let outputs = vec![tree("QueryStmt"), vec![]];
    assert_eq!(OutputGroups::parse(&outputs).lookup_sequence(None), None);
}

#[test]
fn a_directive_restating_its_default_is_not_an_unreproducible_option() {
    let read = |directive: &str| {
        let mut settings = Settings::default();
        let mut defaults = Settings::default();
        crate::corpus::format::apply_directive(directive, &mut settings, &mut defaults);
        settings.config.unreproducible_options
    };
    assert!(read("error_message_mode=multi_line_with_caret").is_empty());
    assert!(!read("error_message_mode=one_line").is_empty());
    assert!(read("parse_location_record_type=PARSE_LOCATION_RECORD_NONE").is_empty());
    assert!(!read("parse_location_record_type=PARSE_LOCATION_RECORD_CODE_SEARCH").is_empty());
    assert!(read("suppress_functions=").is_empty());
    assert!(!read("suppress_functions=IFERROR").is_empty());
}

#[test]
fn the_statement_context_bigquery_has_is_the_one_an_empty_directive_names() {
    let read = |directive: &str| {
        let mut settings = Settings::default();
        let mut defaults = Settings::default();
        crate::corpus::format::apply_directive(directive, &mut settings, &mut defaults);
        (
            settings.config.statement_context_is_module,
            settings.config.other_context,
        )
    };
    assert!(
        !read("statement_context=default").0,
        "DEFAULT is the only statement context BigQuery has, so a case restating it is recorded \
         under BigQuery's own configuration and owes a real answer",
    );
    assert!(
        !read("statement_context=").0,
        "`run_analyzer_test.cc:846` checks `!GetString(kStatementContext).empty()`, so the empty \
         alternative in `[statement_context={{|module}}]` leaves CONTEXT_DEFAULT unchanged",
    );
    assert!(
        read("statement_context=module").0,
        "MODULE is upstream's module system, which BigQuery has no counterpart for",
    );
    assert!(
        read("statement_context=module").1.is_empty(),
        "module cases must reach the analyzer under BigQuery's CONTEXT_DEFAULT; \
         `other_context` would skip them before comparing answers",
    );
}

#[test]
fn a_default_directives_last_alternative_is_the_one_that_carries() {
    let cases = parse_file("synthetic.test", crate::corpus::format::CARRY_FORWARD_FILE);
    crate::corpus::format::assert_last_alternative_carries(
        &cases
            .iter()
            .map(|c| {
                (
                    c.sql.clone(),
                    c.config.features.contains(&LanguageFeature::ForUpdate),
                )
            })
            .collect::<Vec<_>>(),
    );
}
