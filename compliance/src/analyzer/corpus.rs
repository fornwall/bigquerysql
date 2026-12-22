use std::collections::BTreeSet;
use std::path::Path;

use crate::corpus::format::{
    self, CaseConfig, expected_from_lines, joined_sections, read_cases, test_files,
};
pub use crate::corpus::format::{Expected, SECTION_SEPARATOR, escape_one_line, split_position};
use crate::feature::FeatureSet;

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
    pub mode: Mode,
    pub features: FeatureSet,
    pub product_mode: ProductMode,
    pub parameter_mode: ParameterMode,
    pub positional_parameter_types: Vec<bigquerysql::Type>,
    pub allow_undeclared_parameters: bool,
    pub ddl_pseudo_column_callback: bool,
    pub shared_column_id_sequence: bool,
    pub use_database: String,
    pub prepares_database: bool,
    pub parse_multiple: bool,
    pub other_context: BTreeSet<&'static str>,
    pub unreproducible_options: BTreeSet<&'static str>,
    pub unrecognized_directives: BTreeSet<String>,
}

impl Default for Config {
    fn default() -> Self {
        Config {
            mode: Mode::Statement,
            features: FeatureSet::parse("MAXIMUM"),
            product_mode: ProductMode::Internal,
            parameter_mode: ParameterMode::Named,
            positional_parameter_types: Vec::new(),
            allow_undeclared_parameters: false,
            ddl_pseudo_column_callback: false,
            shared_column_id_sequence: false,
            use_database: "SampleCatalog".to_string(),
            prepares_database: false,
            parse_multiple: false,
            other_context: BTreeSet::new(),
            unreproducible_options: BTreeSet::new(),
            unrecognized_directives: BTreeSet::new(),
        }
    }
}

pub type Case = format::Case<Config>;

pub fn read(dir: &Path) -> Vec<Case> {
    let mut cases = Vec::new();
    for path in test_files(dir).expect("a corpus") {
        let file = format::file_name(&path);
        let text = std::fs::read_to_string(&path)
            .unwrap_or_else(|e| panic!("{file} is not readable as UTF-8: {e}"));
        cases.extend(read_cases(&file, &text));
    }
    cases
}

/// The driver options that change an answer in a way this crate does not reproduce, each with the
/// value at which it does not. A flag is `on`, or `off` under its `no_` name.
const UNREPRODUCIBLE_OPTIONS: &[(&str, &str)] = &[
    ("additional_allowed_anonymization_options", "off"),
    ("allow_aggregate_standalone_expression", "off"),
    ("create_new_column_for_each_projected_output", "off"),
    ("debug_string_linear_mode", "off"),
    ("debug_string_use_box_glyphs", "off"),
    ("default_anon_kappa_value", "off"),
    ("disallow_duplicate_options", "off"),
    ("enable_sample_annotation", "off"),
    ("error_message_mode", "multi_line_with_caret"),
    ("googlesql_idstring_allow_unicode_characters", "off"),
    ("parse_location_record_type", "PARSE_LOCATION_RECORD_NONE"),
    ("preserve_column_aliases", "on"),
    ("preserve_unnecessary_cast", "off"),
    ("prune_unused_columns", "on"),
    (
        "replace_table_not_found_error_with_tvf_error_if_applicable",
        "off",
    ),
    ("show_extracted_table_names", "off"),
    ("show_table_resolution_time", "off"),
    ("suppress_functions", ""),
    ("table_for_measure_expr_analysis", "off"),
    ("use_constant_evaluator", "off"),
    ("use_hints_allowlist", "off"),
];

/// Directives that leave the recorded analysis result alone, or whose effect on it is the
/// subject of a rule in `overrides.txt`. Each also has a `no_` form.
const IGNORED_DIRECTIVES: &[&str] = &[
    "allow_internal_error_todo_bug",
    "compare_column_visibility",
    "create_table_like_not_scanned",
    "debug_string_omit_pipe_input_scan_field",
    "enable_literal_replacement",
    "enabled_ast_rewrites",
    "expect_error_location",
    "java",
    "privilege_restriction_table_not_scanned",
    "run_deserializer",
    "run_sqlbuilder",
    "show_referenced_property_graphs",
    "show_resolved_ast",
    "show_sqlbuilder_output",
    "show_strict_mode",
    "sql_builder_target_syntax_mode",
    "sqlbuilder_positional_parameter_mode",
    "sqlbuilder_target_syntax_map_mode",
    "statement_context",
    "supported_generic_entity_types",
    "supported_generic_sub_entity_types",
    "supported_statement_kinds",
    "test_extract_table_names",
    "validate_column_visibility",
];

impl CaseConfig for Config {
    fn apply(&mut self, name: &str, value: &str) {
        match (name, value) {
            ("mode", "" | "statement") => self.mode = Mode::Statement,
            ("mode", "expression") => self.mode = Mode::Expression,
            ("mode", "measure_expression") => self.mode = Mode::MeasureExpression,
            ("mode", "type") => self.mode = Mode::Type,
            ("language_features", _) => self.features = FeatureSet::parse(value),
            ("use_shared_column_id_sequence_number", _) => self.shared_column_id_sequence = true,
            ("use_database", _) => self.use_database = value.to_string(),
            ("prepare_database", _) => self.prepares_database = true,
            ("parse_multiple", _) => self.parse_multiple = true,
            ("no_parse_multiple", _) => self.parse_multiple = false,
            ("product_mode", "external") => self.product_mode = ProductMode::External,
            ("product_mode", "") => {}
            ("product_mode", "internal") => self.product_mode = ProductMode::Internal,
            ("parameter_mode", "named") => self.parameter_mode = ParameterMode::Named,
            ("parameter_mode", "positional") => self.parameter_mode = ParameterMode::Positional,
            ("parameter_mode", "none") => self.parameter_mode = ParameterMode::None,
            ("allow_undeclared_parameters", _) => self.allow_undeclared_parameters = true,
            ("positional_parameter_types", _) => {
                match crate::reference::catalog::positional_parameter_types(value) {
                    Some(types) => self.positional_parameter_types = types,
                    None => _ = self.other_context.insert("positional query parameters"),
                }
            }
            ("in_scope_expression_column_name" | "in_scope_expression_column_type", _) => {
                self.other_context.insert("in_scope_expression_column");
            }
            ("default_timezone", _) => _ = self.other_context.insert("default_timezone"),
            ("default_table_for_subpipeline_stmt", _) => {
                self.other_context.insert("default table for subpipeline");
            }
            ("coerced_query_output_types", "") => {
                self.other_context.remove("coerced_query_output_types");
            }
            ("coerced_query_output_types", _) => {
                self.other_context.insert("coerced_query_output_types");
            }
            ("ddl_pseudo_column_mode", "callback") => self.ddl_pseudo_column_callback = true,
            ("ddl_pseudo_column_mode", "" | "list" | "none") => {
                self.ddl_pseudo_column_callback = false;
            }
            _ => self.apply_option(name, value),
        }
    }

    fn expected(&self, sections: &[&[&str]]) -> Option<Expected> {
        if self.parse_multiple || self.mode == Mode::Type {
            let parts = sections
                .iter()
                .map(|section| expected_from_section(section));
            return joined_sections(parts.collect::<Option<_>>()?);
        }
        // The answer under the default name resolution mode follows a strict mode error.
        let (first, rest) = sections.split_first()?;
        let first_line = format::head_line(first).unwrap_or_default();
        let is_strict = first_line.starts_with(STRICT_MODE_MARKER);
        expected_from_section(if is_strict { rest.first()? } else { first })
    }
}

impl Config {
    fn apply_option(&mut self, name: &str, value: &str) {
        let (option, value) = match name.strip_prefix("no_") {
            Some(option) => (option, "off"),
            None => (name, value),
        };
        let known = UNREPRODUCIBLE_OPTIONS
            .iter()
            .find(|(name, _)| *name == option);
        if let Some((option, reproduced)) = known {
            let is_reproduced = match *reproduced {
                "on" => value != "off",
                "off" => value == "off",
                default => value.is_empty() || value.eq_ignore_ascii_case(default),
            };
            if is_reproduced {
                self.unreproducible_options.remove(option);
            } else {
                self.unreproducible_options.insert(option);
            }
        } else if !IGNORED_DIRECTIVES.contains(&option) {
            let directive = if value.is_empty() {
                name.to_owned()
            } else {
                format!("{name}={value}")
            };
            self.unrecognized_directives.insert(directive);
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

const STRICT_MODE_MARKER: &str = "STRICT MODE ERROR: ";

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

#[cfg(test)]
fn config(directives: &str) -> Config {
    let text = format!("{directives}\nselect 1\n");
    let [case] = &read_cases::<Config>("synthetic.test", &text)[..] else {
        panic!("{directives} is one case")
    };
    case.config.clone()
}

#[test]
fn a_directive_sets_the_mode_it_names() {
    use ParameterMode::{Named, None, Positional};
    for (directive, mode) in [
        ("[mode=statement]", Mode::Statement),
        ("[mode=]", Mode::Statement),
        ("[mode=expression]", Mode::Expression),
        ("[mode=measure_expression]", Mode::MeasureExpression),
        ("[mode=type]", Mode::Type),
    ] {
        assert_eq!(config(directive).mode, mode, "{directive}");
    }
    for (directive, mode) in [
        ("[parameter_mode=named]", Named),
        ("[parameter_mode=positional]", Positional),
        ("[parameter_mode=none]", None),
        ("[allow_undeclared_parameters]", Named),
    ] {
        let config = config(directive);
        assert_eq!(config.parameter_mode, mode, "{directive}");
        assert_eq!(
            config.allow_undeclared_parameters,
            directive.contains("undeclared")
        );
        assert!(config.other_context.is_empty(), "{directive}");
    }
    let external = config("[product_mode=external]");
    assert_eq!(external.product_mode, ProductMode::External);
    let internal = config("[product_mode=external][product_mode=internal]");
    assert_eq!(internal.product_mode, ProductMode::Internal);
}

#[test]
fn positional_parameter_types_are_declared_by_name() {
    use bigquerysql::Type;
    let declared = config("[positional_parameter_types=bool,array<int32>,int64]");
    assert!(declared.other_context.is_empty());
    assert_eq!(
        declared.positional_parameter_types,
        [Type::Bool, Type::Array(Type::Int32.into()), Type::Int64],
    );
}

#[test]
fn a_directive_restating_its_default_asks_for_nothing() {
    for (directive, is_default) in [
        ("[error_message_mode=multi_line_with_caret]", true),
        ("[error_message_mode=one_line]", false),
        (
            "[parse_location_record_type=PARSE_LOCATION_RECORD_NONE]",
            true,
        ),
        (
            "[parse_location_record_type=PARSE_LOCATION_RECORD_CODE_SEARCH]",
            false,
        ),
        ("[suppress_functions=]", true),
        ("[suppress_functions=IFERROR]", false),
        ("[coerced_query_output_types=]", true),
        ("[coerced_query_output_types=struct<string>]", false),
        (
            "[coerced_query_output_types=int64][coerced_query_output_types=]",
            true,
        ),
    ] {
        assert_eq!(
            config(directive) == Config::default(),
            is_default,
            "{directive}"
        );
    }
}

/// What the recorded output of `select 1` under `directives` expects.
#[cfg(test)]
fn expected(directives: &str, output: &str) -> Option<String> {
    let text = format!("{directives}\nselect 1\n--\n{output}");
    let cases = read_cases::<Config>("synthetic.test", &text);
    cases[0]
        .expected
        .as_ref()
        .map(|expected| expected.text().to_owned())
}

#[test]
fn a_recorded_section_ends_where_another_output_starts() {
    const STRICT: &str = "STRICT MODE ERROR: Alias key cannot be used without a qualifier in \
                          strict name resolution mode [at 1:20]\nselect kv, kv.key\n      ^\n";
    for (output, want) in [
        (
            "[PRE-REWRITE AST]\nQueryStmt\n+-query=\n  +-SingleRowScan\n\n\
             [SQLBUILDER_TARGET_SYNTAX_MODE standard]\nSELECT 1;",
            Some("QueryStmt\n+-query=\n  +-SingleRowScan"),
        ),
        (
            "[PRE-REWRITE AST]\nQueryStmt\n+-query=\n  +-ProjectScan\n\nRewrite ERROR: \
             generic::unimplemented: The TYPEOF() operator does not support hints.",
            Some("QueryStmt\n+-query=\n  +-ProjectScan"),
        ),
        (
            "[PRE-REWRITE AST]\nQueryStmt\n+-query=\n  +-WithScan\n\nRewrite ERROR: \
             generic::internal: Resolved AST validation failed: RET_CHECK failure\nQueryStmt\n\
             +-output_column_list=\n| +-TUMBLE.ts_col#4 AS ts_col [TIMESTAMP]",
            Some("QueryStmt\n+-query=\n  +-WithScan"),
        ),
        (
            "QueryStmt\n+-query=\n  +-Literal(type=STRING, value=\"Rewrite ERROR: x\")",
            Some("QueryStmt\n+-query=\n  +-Literal(type=STRING, value=\"Rewrite ERROR: x\")"),
        ),
        (
            "ERROR: Unrecognized name: abc [at 1:8]\nselect abc\n       ^",
            Some("ERROR: Unrecognized name: abc [at 1:8]"),
        ),
        (
            "ERROR: No matching signature for operator ||\n  \
             Argument types: ARRAY<STRING>, ARRAY<INT64>\n  \
             Signature: STRING || ([STRING, ...])\n    \
             Argument 1: Unable to coerce type ARRAY<STRING> to expected type STRING [at 1:8]\n\
             SELECT [\"abc\"] || [2]\n       ^",
            Some(
                "ERROR: No matching signature for operator ||\n  \
                 Argument types: ARRAY<STRING>, ARRAY<INT64>\n  \
                 Signature: STRING || ([STRING, ...])\n    \
                 Argument 1: Unable to coerce type ARRAY<STRING> to expected type STRING [at 1:8]",
            ),
        ),
        (
            "ERROR: Expression columns in a measure expression can only be referenced within an \
             aggregate function call: int64\n== ",
            Some(
                "ERROR: Expression columns in a measure expression can only be referenced within \
                 an aggregate function call: int64",
            ),
        ),
        (
            "ERROR: Invalid table-valued function tvf_joinx [at 2:9]\n\
             |> call tvf_joinx(TABLE KeyValue, INPUT TABLE)\n        ^\n\
             Analysis of table-valued function tvf_joinx failed [at 1:24]\n\
             FROM t1 JOIN t2 USING (x)\n                       ^\n\
             Column x in USING clause not found on left side of join [at 1:24]\n\
             FROM t1 JOIN t2 USING (x)\n                       ^",
            Some("ERROR: Invalid table-valued function tvf_joinx [at 2:9]"),
        ),
        (STRICT, None),
        (
            &format!("{STRICT}--\nERROR: Unrecognized name: x [at 1:25]\nselect x\n   ^"),
            Some("ERROR: Unrecognized name: x [at 1:25]"),
        ),
        (
            &format!("{STRICT}--\nQueryStmt\n+-query=\n  +-ProjectScan"),
            Some("QueryStmt\n+-query=\n  +-ProjectScan"),
        ),
        ("QueryStmt\n--\nCreateViewStmt", Some("QueryStmt")),
    ] {
        assert_eq!(expected("", output).as_deref(), want, "{output}");
    }
}

#[test]
fn a_type_or_several_statements_expect_every_section() {
    for (directives, output, want) in [
        ("[mode=type]", "INT64", Some("INT64")),
        (
            "[mode=type]",
            "INT64\n--\nFAILED reparsing type->DebugString: x",
            Some("INT64\n--\nFAILED reparsing type->DebugString: x"),
        ),
        (
            "[parse_multiple]",
            "QueryStmt\n+-query=\n--\nCreateViewStmt\n+-query=",
            Some("QueryStmt\n+-query=\n--\nCreateViewStmt\n+-query="),
        ),
        (
            "[parse_multiple]",
            "QueryStmt\n--\nERROR: Table not found: t [at 2:15]\nselect * from t",
            Some("QueryStmt\n--\nERROR: Table not found: t [at 2:15]"),
        ),
        (
            "[parse_multiple]",
            "ERROR: Unrecognized name: xyz [at 1:8]",
            Some("ERROR: Unrecognized name: xyz [at 1:8]"),
        ),
        ("[parse_multiple]", "QueryStmt\n--\n", None),
    ] {
        assert_eq!(
            expected(directives, output).as_deref(),
            want,
            "{directives} {output}"
        );
    }
}

#[test]
fn a_variant_expects_the_sections_of_its_group() {
    let variants = |text: &str| -> Vec<(bool, Option<String>)> {
        let cases = read_cases::<Config>("synthetic.test", text);
        let text = |case: Case| case.expected.map(|expected| expected.text().to_owned());
        cases
            .into_iter()
            .map(|case| (case.is_recorded, text(case)))
            .collect()
    };
    let strict = "STRICT MODE ERROR: Alias key cannot be used [at 1:20]";
    assert_eq!(
        variants(&format!(
            "select {{{{key|q1.key|as struct||missing}}}}\n--\nALTERNATION GROUP: key\n--\n{strict}\n\
             --\nERROR: Column name key is ambiguous [at 2:8]\n--\nALTERNATION GROUP: q1.key\n--\n\
             {strict}\n--\nERROR: Name key is ambiguous inside q1 [at 2:11]\n--\n\
             ALTERNATION GROUP: as struct\n--\n{strict}\n--\nALTERNATION GROUP: <empty>\n--\n"
        )),
        [
            (
                true,
                Some("ERROR: Column name key is ambiguous [at 2:8]".to_owned())
            ),
            (
                true,
                Some("ERROR: Name key is ambiguous inside q1 [at 2:11]".to_owned())
            ),
            (true, None),
            (true, None),
            (false, None),
        ],
    );
    assert_eq!(
        variants(
            "[parse_multiple]\nselect 1; create {{|materialized|recursive}} view v as select 1\n--\n\
             ALTERNATION GROUP: <empty>\n--\nQueryStmt\n--\nCreateViewStmt\n--\n\
             ALTERNATION GROUPS:\n    materialized\n    recursive\n--\nQueryStmt\n--\nCreateMaterializedViewStmt\n"
        ),
        [
            (true, Some("QueryStmt\n--\nCreateViewStmt".to_owned())),
            (
                true,
                Some("QueryStmt\n--\nCreateMaterializedViewStmt".to_owned())
            ),
            (
                true,
                Some("QueryStmt\n--\nCreateMaterializedViewStmt".to_owned())
            ),
        ],
    );
}
