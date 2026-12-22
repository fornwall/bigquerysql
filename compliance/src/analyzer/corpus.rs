use std::collections::BTreeSet;
use std::path::Path;

use crate::corpus::format::{
    self, CaseConfig, expected_from_lines, joined_sections, read_cases, test_files,
};
pub use crate::corpus::format::{Expected, SECTION_SEPARATOR, escape_one_line, split_position};
use crate::feature::FeatureSet;
use crate::reference::dump::without_column_accesses;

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
];

impl CaseConfig for Config {
    fn apply(&mut self, name: &str, value: &str) {
        match (name, value) {
            ("mode", "statement") => self.mode = Mode::Statement,
            ("mode", "expression") => self.mode = Mode::Expression,
            ("mode", "measure_expression") => self.mode = Mode::MeasureExpression,
            ("mode", "type") => self.mode = Mode::Type,
            ("language_features", _) => self.features = FeatureSet::parse(value),
            ("use_shared_column_id_sequence_number", _) => self.shared_column_id_sequence = true,
            ("use_database", _) => self.use_database = value.to_string(),
            ("prepare_database", _) => self.prepares_database = true,
            ("parse_multiple", _) => self.parse_multiple = true,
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
    Some(match expected_from_lines(lines)? {
        Expected::Tree(tree) => Expected::Tree(without_column_accesses(&tree)),
        error @ Expected::Error(_) => error,
    })
}
