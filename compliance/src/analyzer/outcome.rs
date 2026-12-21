use crate::analyzer::corpus::{self, Case, Expected, Mode, ParameterMode};
use crate::analyzer::expectations::{SYNTAX_ERROR_PREFIX, recording_allows_syntax_evidence};
use crate::analyzer::{overrides, pacific_time, tables_looked_up_first};
use crate::feature::LanguageFeature;
pub use crate::harness::outcome::Reach;
use crate::harness::outcome::{ErrorMismatch, classify_error};
use crate::reference::catalog::Blocker;
use crate::reference::dump::{upstream_debug_string, upstream_expression_debug_string};
use crate::reference::parameters;
use bigquerysql as fe;
use bigquerysql::{
    AnalyzeOptions, Catalog, Error, ErrorKind, QueryParameters, TemporaryTableHolder, Type,
    encoding::literal::to_identifier_literal,
};
use fe::dialect::{DeprecationWarningExt as _, ErrorExt as _};

fn options_for(case: &Case) -> AnalyzeOptions {
    AnalyzeOptions::default()
        .with_default_time_zone(pacific_time::default_time_zone())
        .with_time_zone_offsets(std::sync::Arc::new(pacific_time::PacificTime))
        .with_temporary_table_holder(TemporaryTableHolder::ScriptOrSession)
        .with_query_parameters(
            match (
                case.config.parameter_mode,
                case.config.allow_undeclared_parameters,
            ) {
                (ParameterMode::Named, false) => parameters::standard_named(&case.config.features),
                (ParameterMode::Named, true) => {
                    parameters::standard_named_allowing_undeclared(&case.config.features)
                }
                (ParameterMode::Positional, false) => QueryParameters::positional(
                    case.config.positional_parameter_types.iter().cloned(),
                ),
                (ParameterMode::Positional, true) => QueryParameters::UndeclaredPositional,
                (ParameterMode::None, _) => QueryParameters::None,
            },
        )
}

pub fn analyze_case(case: &Case, catalog: &dyn Catalog) -> Result<String, Error> {
    match case.mode {
        Mode::Statement if case.config.parse_multiple => analyze_multi(case, catalog),
        Mode::Statement => fe::analyze_with(&case.sql, catalog, &options_for(case))
            .map(|analysis| render(&analysis, &case.sql)),
        Mode::Expression => {
            let expression = fe::parse_expression(&case.sql)?;
            let analysis =
                fe::analyze_expression(&expression, &case.sql, catalog, &options_for(case), None)?;
            Ok(with_deprecation_warnings(
                upstream_expression_debug_string(analysis.expression()),
                analysis.deprecation_warnings(),
                &case.sql,
            ))
        }
        Mode::Type => {
            analyze_type_text(&case.sql, catalog).map(|ty| type_name_with_reparse(&ty, catalog))
        }
        Mode::MeasureExpression => Err(Error::unsupported(
            "mode=measure_expression (no analyzer entry point for a measure expression)",
        )),
    }
}

fn analyze_type_text(sql: &str, catalog: &dyn Catalog) -> Result<fe::AnalyzedType, Error> {
    let ty = fe::parse_type(sql)?;
    fe::analyze_type(&ty, sql, catalog)
}

fn analyze_multi(case: &Case, catalog: &dyn Catalog) -> Result<String, Error> {
    let options = options_for(case);
    let mut rendered: Vec<String> = Vec::new();
    for analysis in fe::analyze_statements(&case.sql, catalog, &options) {
        let answer = analysis.map(|analysis| render(&analysis, &case.sql));
        match answer {
            Ok(dump) => rendered.push(dump.trim_end_matches('\n').to_string()),
            Err(e) if e.kind() == ErrorKind::Unsupported => return Err(e),
            Err(e) if rendered.is_empty() => return Err(e),
            Err(e) => {
                rendered.push(e.upstream_string());
                break;
            }
        }
    }
    Ok(rendered.join(corpus::SECTION_SEPARATOR))
}

fn render(analysis: &bigquerysql::Analysis, sql: &str) -> String {
    with_deprecation_warnings(
        upstream_debug_string(analysis.statement()),
        analysis.deprecation_warnings(),
        sql,
    )
}

/// The tree followed by each warning, as the reference test driver writes them: it strips the
/// tree's trailing whitespace before appending warnings (run_analyzer_test.cc:1583), so one
/// blank line separates them.
fn with_deprecation_warnings(
    mut tree: String,
    warnings: &[fe::DeprecationWarning],
    sql: &str,
) -> String {
    if warnings.is_empty() {
        return tree;
    }
    tree.truncate(tree.trim_end().len());
    for warning in warnings {
        tree.push_str("\n\nDEPRECATION WARNING:\n");
        tree.push_str(&warning.upstream_caret_string(sql));
    }
    tree
}

const DIFFERENT_TYPE_ON_REPARSING: &str = "FAILED: got different type on reparsing DebugString: ";

fn type_name_with_reparse(analyzed: &fe::AnalyzedType, catalog: &dyn Catalog) -> String {
    let spelled = type_name_string(analyzed);
    let failure = match analyze_type_text(&spelled, catalog) {
        Err(e) => format!(
            "FAILED reparsing type->DebugString: {}",
            e.upstream_string().trim_start_matches("ERROR: "),
        ),
        Ok(reparsed) if reparsed.ty != analyzed.ty => {
            format!(
                "{DIFFERENT_TYPE_ON_REPARSING}{}",
                reparsed.ty.debug_string()
            )
        }
        Ok(reparsed) if reparsed != *analyzed => format!(
            "FAILED: got different type modifiers on reparsing DebugString: {}",
            type_modifiers_string(&reparsed),
        ),
        Ok(_) => return spelled,
    };
    format!("{spelled}{}{failure}", corpus::SECTION_SEPARATOR)
}

fn type_name_string(analyzed: &fe::AnalyzedType) -> String {
    type_with_modifiers_string(&analyzed.ty, &analyzed.type_parameters, &analyzed.collation)
}

fn type_with_modifiers_string(
    ty: &Type,
    parameters: &fe::types::TypeParameterTree,
    collation: &fe::types::Collation,
) -> String {
    let child = |ty: &Type, index: usize| {
        let empty = fe::types::TypeParameterTree::default();
        let parameters = parameters.children.get(index).unwrap_or(&empty);
        let collation = match collation {
            fe::types::Collation::Children(children) => children.get(index),
            _ => None,
        }
        .unwrap_or(&fe::types::Collation::Unspecified);
        type_with_modifiers_string(ty, parameters, collation)
    };
    let mut out = match ty {
        Type::Float64 => "DOUBLE".to_string(),
        Type::Float32 => "FLOAT".to_string(),
        Type::Array(element) => format!("ARRAY<{}>", child(element, 0)),
        Type::Range(element) => format!("RANGE<{}>", child(element, 0)),
        Type::Struct(fields) => format!(
            "STRUCT<{}>",
            fields
                .iter()
                .enumerate()
                .map(|(index, field)| match &field.name {
                    Some(name) => format!(
                        "{} {}",
                        to_identifier_literal(name),
                        child(&field.ty, index)
                    ),
                    None => child(&field.ty, index),
                })
                .collect::<Vec<_>>()
                .join(", ")
        ),
        ty => ty.to_string(),
    };
    match parameters.parameters {
        fe::types::TypeParameters::Unspecified => {}
        fe::types::TypeParameters::StringLength(length) => {
            out.push_str(&format!("({})", parameter_bound_string(length)));
        }
        fe::types::TypeParameters::NumericDigits { precision, scale } => {
            out.push_str(&format!("({}, {scale})", parameter_bound_string(precision)));
        }
    }
    if let Some(name) = collation.scalar_name() {
        out.push_str(&format!(" COLLATE '{name}'"));
    }
    out
}

fn parameter_bound_string(bound: fe::types::ParameterBound) -> String {
    match bound {
        fe::types::ParameterBound::Integer(value) => value.to_string(),
        fe::types::ParameterBound::MaxKeyword => "MAX".to_string(),
    }
}

fn type_modifiers_string(analyzed: &fe::AnalyzedType) -> String {
    fn parameters_string(parameters: &fe::types::TypeParameterTree) -> Option<String> {
        if parameters.children.is_empty() {
            parameters.parameters.debug_string()
        } else {
            Some(format!(
                "[{}]",
                parameters
                    .children
                    .iter()
                    .map(|child| { parameters_string(child).unwrap_or_else(|| "null".to_string()) })
                    .collect::<Vec<_>>()
                    .join(",")
            ))
        }
    }
    let mut parts = Vec::new();
    if let Some(parameters) = parameters_string(&analyzed.type_parameters) {
        parts.push(format!("type_parameters:{parameters}"));
    }
    if analyzed.collation.is_specified() {
        parts.push(format!(
            "collation:{}",
            crate::reference::dump::collation_debug_string(&analyzed.collation)
        ));
    }
    if parts.is_empty() {
        "null".to_string()
    } else {
        parts.join(", ")
    }
}

pub fn resolve_case(
    case: &Case,
    catalog: &dyn Catalog,
) -> Option<bigquerysql::resolved::Statement> {
    match case.mode {
        Mode::Statement => fe::analyze_with(&case.sql, catalog, &options_for(case))
            .ok()
            .map(bigquerysql::Analysis::into_statement),
        Mode::Expression | Mode::Type | Mode::MeasureExpression => None,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Reason {
    NoExpectedOutput,
    ForeignCatalog,
    ReservedKeywordBigQueryLacks,
    InapplicableConfiguration,
    UnmodelledContext,
    DdlPseudoColumns,
    Unsupported,
    UnsupportedButRejected,
    CatalogGap,
    PropertyGraphGap,
    TableValuedFunctionGap,
    FunctionGap,
    TypeGap,
    ModelGap,
    ConnectionGap,
    CatalogObjectTypeBigQueryLacks,
    CatalogObjectCapabilityBigQueryLacks,
    NotATableName,
    SharedColumnIdSequence,
    WrongTree,
    NoTree,
    NoError,
    WrongErrorMessage,
    WrongErrorPosition,
    WrongError,
    ConfigurationBigQueryLacks,
    FeatureOffBigQueryHasIt,
    FeatureOnBigQueryLacksIt,
    ProductModeInternal,
}

impl Reason {
    pub fn label(self) -> &'static str {
        match self {
            Reason::NoExpectedOutput => "no expected output recorded",
            Reason::ForeignCatalog => "recorded against another catalog (use_database)",
            Reason::ReservedKeywordBigQueryLacks => {
                "recorded with a keyword reserved that BigQuery does not reserve"
            }
            Reason::InapplicableConfiguration => {
                "recorded with an analyzer configuration BigQuery does not expose"
            }
            Reason::UnmodelledContext => "needs analyzer context we cannot set",
            Reason::DdlPseudoColumns => "recorded with a DDL pseudo-column callback",
            Reason::Unsupported => "Unsupported (not implemented yet)",
            Reason::UnsupportedButRejected => {
                "Unsupported, but an error is expected (nothing to implement)"
            }
            Reason::CatalogGap => "catalog fixture does not model the table",
            Reason::PropertyGraphGap => "catalog fixture does not model the property graph",
            Reason::TableValuedFunctionGap => {
                "catalog fixture does not model the table-valued function"
            }
            Reason::FunctionGap => "catalog fixture does not model the sample catalog's function",
            Reason::TypeGap => "catalog fixture does not model the sample catalog's type",
            Reason::ModelGap => "catalog fixture does not model the sample catalog's model",
            Reason::ConnectionGap => {
                "catalog fixture does not model the sample catalog's connection"
            }
            Reason::CatalogObjectTypeBigQueryLacks => {
                "recorded over a sample-catalog object typed with something BigQuery does not have"
            }
            Reason::CatalogObjectCapabilityBigQueryLacks => {
                "recorded over a sample-catalog object with a catalog capability BigQuery has no \
                 counterpart for"
            }
            Reason::NotATableName => {
                "Table not found, for a name the sample catalog has no table of"
            }
            Reason::SharedColumnIdSequence => "recorded with a shared column-id sequence",
            Reason::WrongTree => "wrong tree",
            Reason::NoTree => "tree expected, we errored",
            Reason::NoError => "error expected, we resolved",
            Reason::WrongErrorMessage => "wrong error message (position matches)",
            Reason::WrongErrorPosition => "wrong error position (message matches)",
            Reason::WrongError => "wrong error (message and position)",
            Reason::ConfigurationBigQueryLacks => "recorded under a configuration BigQuery lacks",
            Reason::FeatureOffBigQueryHasIt => "recorded with a feature off that BigQuery has",
            Reason::FeatureOnBigQueryLacksIt => "recorded with a feature on that BigQuery lacks",
            Reason::ProductModeInternal => {
                "recorded under PRODUCT_INTERNAL (BigQuery is PRODUCT_EXTERNAL)"
            }
        }
    }

    /// Whether a case failing for this reason passes against BigQuery's own
    /// answer instead, as a `passing(override)` row.
    pub fn is_override(self) -> bool {
        matches!(
            self,
            Reason::ConfigurationBigQueryLacks
                | Reason::FeatureOffBigQueryHasIt
                | Reason::FeatureOnBigQueryLacksIt
                | Reason::ProductModeInternal
        )
    }

    /// Whether this reason is a difference between our output and the
    /// expected output, as opposed to a case that could not be compared.
    pub fn is_comparison(self) -> bool {
        matches!(
            self,
            Reason::SharedColumnIdSequence
                | Reason::WrongTree
                | Reason::NoTree
                | Reason::NoError
                | Reason::WrongErrorMessage
                | Reason::WrongErrorPosition
                | Reason::WrongError
        )
    }

    /// The reason a recording under the other setting of `feature` than BigQuery's differs.
    pub fn for_feature(feature: LanguageFeature) -> Reason {
        if feature.enabled() {
            Reason::FeatureOffBigQueryHasIt
        } else {
            Reason::FeatureOnBigQueryLacksIt
        }
    }

    pub fn reach(self) -> Reach {
        match self {
            Reason::NoExpectedOutput | Reason::ForeignCatalog => Reach::Never,
            // The case's SQL, driver configuration or catalog object makes the
            // recording inapplicable to BigQuery. Unlike an override, nothing
            // replaces the recording, so the case is ignored rather than
            // passing. A PROTO, ENUM or MAP column is not a fixture gap,
            // since BigQuery has no such type to model it with; a catalog
            // capability such as `Table::ColumnListMode` has no SQL a dry run
            // could name. `crate::reference::catalog::Blocker` records both.
            Reason::ReservedKeywordBigQueryLacks
            | Reason::InapplicableConfiguration
            | Reason::CatalogObjectTypeBigQueryLacks
            | Reason::CatalogObjectCapabilityBigQueryLacks => Reach::Never,

            Reason::CatalogGap
            | Reason::PropertyGraphGap
            | Reason::TableValuedFunctionGap
            | Reason::FunctionGap
            | Reason::TypeGap
            | Reason::ModelGap
            | Reason::ConnectionGap => Reach::Harness,
            Reason::DdlPseudoColumns | Reason::SharedColumnIdSequence => Reach::Harness,
            Reason::UnmodelledContext => Reach::Harness,
            Reason::ConfigurationBigQueryLacks
            | Reason::FeatureOffBigQueryHasIt
            | Reason::FeatureOnBigQueryLacksIt
            | Reason::ProductModeInternal => Reach::Harness,

            Reason::Unsupported
            | Reason::UnsupportedButRejected
            | Reason::NotATableName
            | Reason::WrongTree
            | Reason::NoTree
            | Reason::NoError
            | Reason::WrongErrorMessage
            | Reason::WrongErrorPosition
            | Reason::WrongError => Reach::Library,
        }
    }
}

pub type Evaluation = crate::harness::outcome::Evaluation<Reason>;

pub const RESOLVED_SUCCESSFULLY: &str = "(resolved successfully)";

pub fn evaluate(case: &Case, catalog: &dyn Catalog, override_line: Option<&str>) -> Evaluation {
    let mut evaluation = evaluate_against_recording(case, catalog, override_line);
    if evaluation
        .reason
        .is_some_and(|reason| reason.reach() == Reach::Never)
    {
        return evaluation;
    }
    if let Some((reason, why)) =
        tables_looked_up_first::bigquery_cannot_pose(case, catalog, override_line.is_some())
    {
        evaluation.reason = Some(reason);
        evaluation.actual = why;
        return evaluation;
    }
    if !evaluation.reason.is_some_and(Reason::is_comparison) {
        return evaluation;
    }
    let options = options_explaining(case, &evaluation);
    let Evaluation {
        actual, expected, ..
    } = &evaluation;
    let found = overrides::find(case, actual, expected, &options).or_else(|| {
        let option = options.first()?;
        let why = "a setting this crate has no counterpart for";
        Some((
            Reason::UnmodelledContext,
            format!("{actual}\n\n(recorded under [{option}], {why})"),
        ))
    });
    if let Some((reason, actual)) = found {
        evaluation.reason = Some(reason);
        evaluation.actual = actual;
    }
    evaluation
}

const TREE_DIFFERENCES: &[Reason] = &[Reason::WrongTree, Reason::SharedColumnIdSequence];

/// Driver options with a bounded effect on an answer, and the differences each can explain.
/// `DebugStringConfig`'s two only change how run_analyzer_test.cc renders a resolved tree.
/// parse_location_record_type also adds resolved_node.cc's `parse_location` field, and the
/// locations it records can move an error: an option's location exists only under it
/// (resolver.cc:1033), and the MATCH_RECOGNIZE option error (resolver_query.cc:13551-13553)
/// and a subscript's call error (resolver_expr.cc:8164-8169) are placed by it. No resolver read
/// of it decides a verdict or a message.
const BOUNDED_OPTIONS: &[(&str, &[Reason])] = &[
    ("debug_string_linear_mode", TREE_DIFFERENCES),
    ("debug_string_use_box_glyphs", TREE_DIFFERENCES),
    (
        "parse_location_record_type",
        &[
            Reason::WrongTree,
            Reason::SharedColumnIdSequence,
            Reason::WrongErrorPosition,
        ],
    ),
];

/// The options the case is recorded under, which this crate does not reproduce, that could be why
/// `evaluation` differs.
pub(super) fn options_explaining(case: &Case, evaluation: &Evaluation) -> Vec<&'static str> {
    let explains = |option: &&str| {
        BOUNDED_OPTIONS
            .iter()
            .find(|(name, _)| name == option)
            .is_none_or(|(_, reasons)| evaluation.reason.is_some_and(|r| reasons.contains(&r)))
    };
    let options = case.config.unreproducible_options.iter().copied();
    options.filter(explains).collect()
}

pub(super) fn evaluate_against_recording(
    case: &Case,
    catalog: &dyn Catalog,
    override_line: Option<&str>,
) -> Evaluation {
    let fail = |reason: Reason, expected: String, actual: String| Evaluation {
        reason: Some(reason),
        expected,
        actual,
    };

    let Some(recorded) = &case.expected else {
        return fail(Reason::NoExpectedOutput, String::new(), String::new());
    };
    let overridden;
    let expected = match override_line {
        None => recorded,
        Some(line) => {
            assert!(
                matches!(recorded, Expected::Error { line, .. }
                    if recording_allows_syntax_evidence(line)),
                "an override may only displace a recorded SYNTAX ERROR, and {} records \
                 something else",
                case.key(),
            );
            assert!(
                line.starts_with(SYNTAX_ERROR_PREFIX),
                "an override line must itself be a syntax error, got {line:?}",
            );
            overridden = Expected::error(line);
            &overridden
        }
    };
    let expected_text = expected.text().to_owned();

    if case.config.use_database != "SampleCatalog" || case.config.prepares_database {
        return fail(
            Reason::ForeignCatalog,
            expected_text,
            format!("use_database={}", case.config.use_database),
        );
    }
    if let Some(what) = case.config.other_context.iter().next() {
        return fail(
            Reason::UnmodelledContext,
            expected_text,
            format!("needs {what}"),
        );
    }
    if case.config.ddl_pseudo_column_callback {
        return fail(
            Reason::DdlPseudoColumns,
            expected_text,
            "recorded under ddl_pseudo_column_mode=callback (run_analyzer_test.cc:808-829); \
             the front end declares BigQuery's two and takes no callback"
                .into(),
        );
    }

    match (analyze_case(case, catalog), expected) {
        (Ok(dump), Expected::Tree(want)) => {
            let got = dump.trim_end_matches('\n').to_string();
            if &got == want {
                return Evaluation {
                    reason: None,
                    expected: expected_text,
                    actual: got,
                };
            }
            let reason = if case.config.shared_column_id_sequence
                && erase_column_ids(want) == erase_column_ids(&got)
            {
                Reason::SharedColumnIdSequence
            } else {
                Reason::WrongTree
            };
            fail(reason, expected_text, got)
        }
        (Ok(_), Expected::Error { .. }) => {
            fail(Reason::NoError, expected_text, RESOLVED_SUCCESSFULLY.into())
        }
        (Err(e), expected) if e.kind() == ErrorKind::Unsupported => fail(
            match expected {
                Expected::Tree(_) => Reason::Unsupported,
                Expected::Error { .. } => Reason::UnsupportedButRejected,
            },
            expected_text,
            format!("Unsupported: {}", e.message()),
        ),
        (Err(e), expected) => {
            let got = e.upstream_string();
            let reason = match expected {
                Expected::Tree(_) => Some(Reason::NoTree),
                Expected::Error {
                    line,
                    message,
                    position,
                } => (&got != line).then(|| {
                    match classify_error(&got, message, position.as_deref()) {
                        ErrorMismatch::Position => Reason::WrongErrorPosition,
                        ErrorMismatch::Message => Reason::WrongErrorMessage,
                        ErrorMismatch::Whole => Reason::WrongError,
                    }
                }),
            };
            match (reason, missing_catalog_object(&got)) {
                (Some(_), Some(missing))
                    if missing.is_the_fixtures()
                        && missing.upstream_resolved(expected, &case.sql) =>
                {
                    fail(missing.reason, expected_text, missing.worklist_key())
                }
                (Some(_), Some(missing)) if missing.reason == Reason::CatalogGap => {
                    fail(Reason::NotATableName, expected_text, got)
                }
                _ => Evaluation {
                    reason,
                    expected: expected_text,
                    actual: got,
                },
            }
        }
    }
}

pub const IS_A_CATALOG_GAP: [Reason; 7] = [
    Reason::CatalogGap,
    Reason::PropertyGraphGap,
    Reason::TableValuedFunctionGap,
    Reason::FunctionGap,
    Reason::TypeGap,
    Reason::ModelGap,
    Reason::ConnectionGap,
];

#[derive(Debug)]
pub struct MissingObject<'a> {
    pub reason: Reason,
    pub written: &'a str,
    noun: &'static str,
    declared: Option<&'static str>,
    shared_with_columns: bool,
}

impl MissingObject<'_> {
    pub fn is_the_fixtures(&self) -> bool {
        self.declared.is_some()
    }

    /// Whether `recorded` shows upstream resolving the declined name. Only a name the sentence
    /// shares with columns and range variables needs showing. A tree must hold the constant.
    /// An error shows no resolution, so the statement must write the name once, unqualified,
    /// and upstream must not report that same name missing.
    fn upstream_resolved(&self, recorded: &Expected, sql: &str) -> bool {
        let Some(name) = self.declared.filter(|_| self.shared_with_columns) else {
            return true;
        };
        match recorded {
            Expected::Tree(tree) => {
                tree.match_indices(&format!("Constant({name}"))
                    .any(|(at, constant)| {
                        matches!(tree[at + constant.len()..].chars().next(), Some(',' | '.'))
                    })
            }
            Expected::Error { line, .. } => {
                unqualified_uses(sql, name) == 1
                    && missing_catalog_object(line)
                        .is_none_or(|theirs| theirs.declared != Some(name))
            }
        }
    }

    pub fn worklist_key(&self) -> String {
        format!("{} {}", self.noun, self.declared.unwrap_or(self.written))
    }
}

#[derive(Debug)]
pub struct NotFound {
    pub prefix: &'static str,
    /// `None` where the sentence also reports names that are no catalog object, such as a
    /// column: a name is then one only where an out-of-reach blocker declines it and the
    /// recording shows upstream resolving it.
    pub reason: Option<Reason>,
    pub noun: &'static str,
    pub omissions: &'static [crate::reference::catalog::Omission],
}

pub const NOT_FOUND: [NotFound; 8] = [
    NotFound {
        prefix: "ERROR: Table not found: ",
        reason: Some(Reason::CatalogGap),
        noun: "table",
        omissions: crate::reference::catalog::UNMODELLED_TABLES,
    },
    NotFound {
        prefix: "ERROR: Not found: Property graph ",
        reason: Some(Reason::PropertyGraphGap),
        noun: "property graph",
        omissions: crate::reference::catalog::UNMODELLED_PROPERTY_GRAPHS,
    },
    NotFound {
        prefix: "ERROR: Table-valued function not found: ",
        reason: Some(Reason::TableValuedFunctionGap),
        noun: "table-valued function",
        omissions: crate::reference::catalog::UNMODELLED_TABLE_VALUED_FUNCTIONS,
    },
    NotFound {
        prefix: "ERROR: Function not found: ",
        reason: Some(Reason::FunctionGap),
        noun: "function",
        omissions: crate::reference::catalog::UNMODELLED_FUNCTIONS,
    },
    NotFound {
        prefix: "ERROR: Type not found: ",
        reason: Some(Reason::TypeGap),
        noun: "type",
        omissions: crate::reference::catalog::UNMODELLED_TYPES,
    },
    NotFound {
        prefix: "ERROR: Model not found: ",
        reason: Some(Reason::ModelGap),
        noun: "model",
        omissions: &[],
    },
    NotFound {
        prefix: "ERROR: Connection not found: ",
        reason: Some(Reason::ConnectionGap),
        noun: "connection",
        omissions: &[],
    },
    NotFound {
        prefix: "ERROR: Unrecognized name: ",
        reason: None,
        noun: "name",
        omissions: crate::reference::catalog::UNMODELLED_CONSTANTS,
    },
];

fn same_catalog_name(declared: &str, written: &str) -> bool {
    let mut declared = declared.bytes().filter(|b| *b != b'`');
    let mut written = written.bytes().filter(|b| *b != b'`');
    loop {
        match (declared.next(), written.next()) {
            (None, None) => break true,
            (Some(a), Some(b)) if a.eq_ignore_ascii_case(&b) => {}
            _ => break false,
        }
    }
}

pub fn missing_catalog_object(error: &str) -> Option<MissingObject<'_>> {
    NOT_FOUND.iter().find_map(|kind| {
        let rest = error.strip_prefix(kind.prefix)?;
        let written = rest.split_once(" [at ").map_or(rest, |(name, _)| name);
        let written = written
            .split_once("; Did you mean ")
            .map_or(written, |(name, _)| name);
        let omission = kind
            .omissions
            .iter()
            .find(|omission| same_catalog_name(omission.name, written));
        let reason = match omission.map(|omission| omission.blocker) {
            Some(Blocker::BigQueryLacksTheType) => Reason::CatalogObjectTypeBigQueryLacks,
            Some(Blocker::BigQueryLacksTheCapability) => {
                Reason::CatalogObjectCapabilityBigQueryLacks
            }
            _ => kind.reason?,
        };
        (!written.is_empty()).then(|| MissingObject {
            reason,
            written,
            noun: kind.noun,
            declared: omission.map(|omission| omission.name),
            shared_with_columns: kind.reason.is_none(),
        })
    })
}

/// How often `sql` writes `name` as a whole word that no dot qualifies.
fn unqualified_uses(sql: &str, name: &str) -> usize {
    let is_name_byte = |b: u8| b.is_ascii_alphanumeric() || b == b'_';
    let (sql, name) = (sql.to_ascii_lowercase(), name.to_ascii_lowercase());
    sql.match_indices(&name)
        .filter(|(at, _)| {
            let before = sql[..*at].bytes().next_back();
            let after = sql[at + name.len()..].bytes().next();
            !before.is_some_and(|b| is_name_byte(b) || b == b'.')
                && !after.is_some_and(is_name_byte)
        })
        .count()
}

pub fn missing_catalog_table(error: &str) -> Option<&str> {
    let missing = missing_catalog_object(error)?;
    (missing.reason == Reason::CatalogGap).then_some(missing.written)
}

fn erase_column_ids(dump: &str) -> String {
    let bytes = dump.as_bytes();
    let mut out = String::with_capacity(dump.len());
    let mut i = 0;
    while i < bytes.len() {
        let c = dump[i..].chars().next().expect("char boundary");
        out.push(c);
        i += c.len_utf8();
        if c == '#' {
            while bytes.get(i).is_some_and(u8::is_ascii_digit) {
                i += 1;
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::analyzer::testdata_dir;
    use crate::harness::word::uses_word;
    use crate::reference::catalog::sample_catalog;
    use bigquerysql::SimpleCatalog;
    use bigquerysql::types::{EnumType, EnumValue};

    fn case(sql: &str, recorded: &str) -> Case {
        let recorded = match recorded.strip_prefix("ERROR: ") {
            Some(_) => Expected::error(recorded),
            None => Expected::Tree(recorded.to_owned()),
        };
        Case::statement("synthetic.test", sql, Some(recorded))
    }

    fn answer(mode: Mode, sql: &str, catalog: &dyn Catalog) -> String {
        let mut case = case(sql, "ERROR: unread [at 1:1]");
        case.mode = mode;
        analyze_case(&case, catalog).unwrap_or_else(|e| e.upstream_string())
    }

    #[test]
    fn a_standalone_type_answers_as_handle_one_type_records_it() {
        for (sql, expected) in [
            ("int64", "INT64"),
            ("ByTeS", "BYTES"),
            ("struct<x int64, string>", "STRUCT<x INT64, STRING>"),
            ("string(10)", "STRING(10)"),
            ("bytes(MAX)", "BYTES(MAX)"),
            ("numeric(7)", "NUMERIC(7, 0)"),
            ("bignumeric(MAX, 2)", "BIGNUMERIC(MAX, 2)"),
            ("array<string(10)>", "ARRAY<STRING(10)>"),
            ("string collate 'und:ci'", "STRING COLLATE 'und:ci'"),
            (
                "struct<a array<string(10) collate 'und:ci'>, b bytes(MAX), c numeric(4, 2)>",
                "STRUCT<a ARRAY<STRING(10) COLLATE 'und:ci'>, b BYTES(MAX), c NUMERIC(4, 2)>",
            ),
            (
                "float64",
                "DOUBLE\n--\nFAILED reparsing type->DebugString: Type not found: DOUBLE [at 1:1]",
            ),
            (
                "array<struct<`select` float64>>",
                "ARRAY<STRUCT<`select` DOUBLE>>\n--\n\
                 FAILED reparsing type->DebugString: Type not found: DOUBLE [at 1:23]",
            ),
        ] {
            assert_eq!(
                answer(Mode::Type, sql, &sample_catalog()),
                expected,
                "{sql}"
            );
        }

        let test_enum = EnumType::from_proto("pkg.TestEnum", vec![EnumValue::new("ZERO", 0)]);
        let catalog = SimpleCatalog::new()
            .with_type(["TestEnum"], Type::Enum(test_enum.into()))
            .with_type(["pkg.TestEnum"], Type::Int64);
        assert_eq!(
            answer(Mode::Type, "array<TestEnum>", &catalog),
            "ARRAY<`pkg.TestEnum`>\n--\n\
             FAILED: got different type on reparsing DebugString: ARRAY<INT64>",
        );
    }

    #[test]
    fn a_standalone_expression_resolves_in_scalar_context() {
        for (sql, expected) in [
            ("123", "Literal(type=INT64, value=123)\n"),
            (
                "sum(123)",
                "ERROR: Aggregate function SUM not allowed in standalone expression [at 1:1]",
            ),
            (
                "row_number() OVER ()",
                "ERROR: Analytic function not allowed in standalone expression [at 1:1]",
            ),
        ] {
            assert_eq!(answer(Mode::Expression, sql, &sample_catalog()), expected);
        }
    }

    #[test]
    fn a_missing_name_is_a_fixture_gap_only_where_the_fixture_lists_it() {
        use Reason::*;
        for (error, reason, listed, key) in [
            (
                "Not found: Property graph aml_dml",
                PropertyGraphGap,
                true,
                "property graph aml_dml",
            ),
            (
                "Not found: Property graph aml_dynamic",
                CatalogObjectCapabilityBigQueryLacks,
                true,
                "property graph aml_dynamic",
            ),
            (
                "Not found: Property graph amt",
                PropertyGraphGap,
                false,
                "property graph amt",
            ),
            (
                "Table not found: NoSuchTable; Did you mean SuchTable? [at 1:7]",
                CatalogGap,
                false,
                "table NoSuchTable",
            ),
            (
                "Table not found: KeyValue [at 2:6]",
                CatalogGap,
                false,
                "table KeyValue",
            ),
            (
                "Table not found: KeyValueFindOnly [at 2:6]",
                CatalogObjectCapabilityBigQueryLacks,
                true,
                "table KeyValueFindOnly",
            ),
            (
                "Table not found: AsStructView [at 1:15]",
                CatalogObjectCapabilityBigQueryLacks,
                true,
                "table AsStructView",
            ),
            (
                "Table not found: AsScalarView [at 1:15]",
                CatalogObjectCapabilityBigQueryLacks,
                true,
                "table AsScalarView",
            ),
            (
                "Table not found: TestStructWithUidValueTable [at 1:15]",
                CatalogGap,
                true,
                "table TestStructWithUidValueTable",
            ),
            (
                "Table-valued function not found: vector_search [at 1:15]",
                TableValuedFunctionGap,
                false,
                "table-valued function vector_search",
            ),
            (
                "Table-valued function not found: tvf_relation_arg_scalar_arg_named_lambda [at 2:9]",
                CatalogObjectCapabilityBigQueryLacks,
                true,
                "table-valued function tvf_relation_arg_scalar_arg_named_lambda",
            ),
            (
                "Function not found: fn_array_filter [at 1:8]",
                FunctionGap,
                true,
                "function fn_array_filter",
            ),
            (
                "Function not found: nested_catalog.fn_for_argument_alias [at 1:8]",
                CatalogObjectCapabilityBigQueryLacks,
                true,
                "function nested_catalog.fn_for_argument_alias",
            ),
            (
                "Function not found: MAP_GET [at 1:8]",
                FunctionGap,
                false,
                "function MAP_GET",
            ),
            (
                "Type not found: googlesql_test.TestEnum [at 1:21]",
                CatalogObjectTypeBigQueryLacks,
                true,
                "type googlesql_test.TestEnum",
            ),
            (
                "Type not found: `googlesql_test.TestEnum` [at 1:21]",
                CatalogObjectTypeBigQueryLacks,
                true,
                "type googlesql_test.TestEnum",
            ),
            (
                "Type not found: googlesql_test.TestApproxDistanceFunctionOptionsProto [at 1:12]",
                CatalogObjectTypeBigQueryLacks,
                true,
                "type googlesql_test.TestApproxDistanceFunctionOptionsProto",
            ),
            (
                "Type not found: DeclInt [at 1:21]",
                TypeGap,
                true,
                "type DeclInt",
            ),
            (
                "Type not found: int32 [at 1:18]",
                TypeGap,
                false,
                "type int32",
            ),
            (
                "Type not found: VECTOR [at 1:18]",
                TypeGap,
                false,
                "type VECTOR",
            ),
            (
                "Model not found: randommodel [at 2:27]",
                ModelGap,
                false,
                "model randommodel",
            ),
            (
                "Connection not found: nested_catalog.connection2 [at 2:16]",
                ConnectionGap,
                false,
                "connection nested_catalog.connection2",
            ),
            (
                "Unrecognized name: JSON_ENUM [at 1:62]",
                CatalogObjectTypeBigQueryLacks,
                true,
                "name JSON_ENUM",
            ),
            (
                "Unrecognized name: nested_catalog [at 1:8]",
                CatalogObjectCapabilityBigQueryLacks,
                true,
                "name nested_catalog",
            ),
        ] {
            let error = format!("ERROR: {error}");
            let missing = missing_catalog_object(&error).expect("a name is missing");
            assert_eq!(
                (
                    missing.reason,
                    missing.is_the_fixtures(),
                    missing.worklist_key().as_str()
                ),
                (reason, listed, key),
                "{error}",
            );
        }
        // Columns are unrecognized names too, and BigQuery has INT64 constants.
        for name in ["TestConstantInt64", "Key"] {
            let error = format!("ERROR: Unrecognized name: {name} [at 1:8]");
            assert!(missing_catalog_object(&error).is_none(), "{name}");
        }
    }

    #[test]
    fn a_listed_constant_counts_only_where_the_recording_shows_it_resolved() {
        let nested = "ERROR: Unrecognized name: nested_catalog [at 1:8]";
        for (ours, recorded, sql, resolved) in [
            (
                nested,
                "| +-TestConstantBool#1 := Constant(nested_catalog.TestConstantBool, type=BOOL)",
                "SELECT nested_catalog.TestConstantBool;",
                true,
            ),
            (
                nested,
                "| +-nested_catalog.TestConstantBool#2 AS TestConstantBool [INT64]",
                "SELECT nested_catalog.TestConstantBool\n\
                 FROM (\n  SELECT 0 AS TestConstantBool\n) AS nested_catalog",
                false,
            ),
            (
                nested,
                "| +-KnownConstant#1 := Constant(nested_catalog_with_constant.KnownConstant)",
                "SELECT nested_catalog_with_constant.KnownConstant;",
                false,
            ),
            (
                nested,
                "ERROR: Unrecognized name: nested_catalog.TestConstantBol; Did you mean \
                 nested_catalog.TestConstantBool? [at 1:8]",
                "SELECT nested_catalog.TestConstantBol",
                true,
            ),
            (
                nested,
                "ERROR: Table-valued function TVF_ONE_RELATION_ARG_WITH_FIXED_OUTPUT argument 1 \
                 must be a relation (i.e. table subquery) [at 3:45]",
                "with nested_catalog as (select true as val)\nselect mytvf.column_bool\n\
                 from tvf_one_relation_arg_with_fixed_output(nested_catalog.KeyValue) as mytvf",
                false,
            ),
            (
                "ERROR: Unrecognized name: JSON_ENUM [at 1:62]",
                "ERROR: No matching signature for aggregate operator SUM in DIFFERENTIAL_PRIVACY \
                 context for argument types: INT64, DIFFERENTIAL_PRIVACY_REPORT_FORMAT [at 1:34]",
                "select with differential_privacy sum(int64, report_format => JSON_ENUM)\n\
                 from SimpleTypesWithAnonymizationUid;",
                true,
            ),
            (
                "ERROR: Unrecognized name: nested_catalog_with_constant [at 1:8]",
                "ERROR: Unrecognized name: nested_catalog_with_constant; Did you mean \
                 nested_catalog_with_catalog? [at 1:8]",
                "SELECT nested_catalog_with_constant;",
                false,
            ),
            (
                "ERROR: Table not found: KeyValueFindOnly [at 2:6]",
                "QueryStmt",
                "select 1",
                true,
            ),
        ] {
            let missing = missing_catalog_object(ours).expect("a name is missing");
            let recorded = case(sql, recorded).expected.expect("a recording");
            assert_eq!(missing.upstream_resolved(&recorded, sql), resolved, "{sql}");
        }
    }

    #[test]
    fn every_name_the_fixture_lists_as_missing_is_in_the_corpus() {
        let cases = corpus::read(&testdata_dir());
        let sql: Vec<_> = cases.iter().map(|case| case.sql.replace('`', "")).collect();
        let unused: Vec<_> = NOT_FOUND
            .iter()
            .flat_map(|kind| kind.omissions)
            .map(|omission| omission.name)
            .filter(|name| !sql.iter().any(|sql| uses_word(sql, name)))
            .collect();
        assert_eq!(unused, [""; 0]);
    }

    #[test]
    fn a_sample_catalog_model_or_connection_resolves_against_the_fixture() {
        for sql in [
            "SELECT * FROM tvf_one_connection_arg_with_fixed_output(connection connection1)",
            "SELECT * FROM tvf_one_connection_arg_with_fixed_output(connection connection2)",
            "SELECT * FROM tvf_one_connection_arg_with_fixed_output(connection connection3)",
            "SELECT * FROM tvf_one_connection_arg_with_fixed_output(connection NestedConnection)",
            "SELECT * FROM tvf_one_connection_arg_with_fixed_output(\n    \
             connection nested_catalog.NestedConnection)",
            "SELECT * FROM tvf_one_connection_arg_with_fixed_output(\n    \
             connection nested_catalog.connection1)",
            "SELECT * FROM tvf_one_connection_arg_with_fixed_output(\n    \
             connection nested_catalog.connection2)",
            "SELECT * FROM tvf_one_connection_arg_with_fixed_output(\
             connection `$connection_default`)",
            "select * from tvf_one_relation_arg_with_fixed_output(connection connection1)",
            "SELECT double, string FROM tvf_one_relation_one_model_arg_with_fixed_output(\n    \
             table keyvalue, model OneDoubleOneStringModel)",
            "SELECT * FROM tvf_one_relation_one_model_arg_with_fixed_output(\n    \
             table keyvalue, model onedoubletwooutputmodel)",
            "SELECT * FROM tvf_one_relation_one_model_arg_with_fixed_output(\n    \
             table keyvalue, model OneDoubleModel)",
            "SELECT * FROM tvf_one_relation_one_model_arg_with_fixed_output(\n    \
             model onedoubletwooutputmodel, model onedoubletwooutputmodel)",
        ] {
            let answer = answer(Mode::Statement, sql, &sample_catalog());
            let missing = ["ERROR: Model not found: ", "ERROR: Connection not found: "];
            assert!(
                !missing.iter().any(|error| answer.starts_with(error)),
                "{answer}"
            );
        }
    }

    #[test]
    fn the_fixture_has_value_tables_and_queries_can_make_them() {
        let catalog = sample_catalog();
        for name in ["TestStructValueTable", "Int64ValueTable"] {
            let table = catalog.find_table(&[name]).expect(name);
            assert!(table.is_value_table(), "{name}");
        }
        for sql in [
            "WITH AsStructView AS (SELECT AS STRUCT 1 AS a, 2 AS b) SELECT * FROM AsStructView",
            "SELECT * FROM (SELECT AS VALUE '123') AS AsScalarView",
            "SELECT ab FROM OneStructView",
        ] {
            let tree = answer(Mode::Statement, sql, &catalog);
            let case = case(sql, tree.trim_end());
            assert_eq!(evaluate(&case, &catalog, None).reason, None, "{sql}");
        }
    }

    #[test]
    fn erasing_column_ids_keeps_the_producer_and_the_name() {
        assert_eq!(
            erase_column_ids("| +-$query.Key#13 AS Key [INT64]"),
            "| +-$query.Key# AS Key [INT64]",
        );
    }

    #[test]
    fn a_later_unsupported_statement_answers_for_the_case() {
        let run = |sql: &str| {
            let mut case = case(sql, "unread");
            case.config.parse_multiple = true;
            analyze_case(&case, &sample_catalog())
        };
        let first = run("select 1;\n").expect("one statement");
        assert!(first.starts_with("QueryStmt") && !first.contains(corpus::SECTION_SEPARATOR));
        let error = run("select 1;\nexecute immediate 'select 2';\n").expect_err("unsupported");
        assert_eq!(error.kind(), ErrorKind::Unsupported);
        assert!(error.message().contains("EXECUTE IMMEDIATE"), "{error}");
        let both = run("select 1;\nselect * from no_such_table;\n").expect("two sections");
        assert!(
            both.ends_with("\n--\nERROR: Table not found: no_such_table [at 2:15]"),
            "{both}",
        );
    }

    #[test]
    fn a_measured_syntax_error_replaces_the_recorded_one_and_is_compared() {
        let catalog = sample_catalog();
        let sql = "select 1 from KeyValue kv1 join KeyValue kv2 using (Key) on true";
        let ours = answer(Mode::Statement, sql, &catalog);
        let case = case(
            sql,
            "ERROR: Syntax error: something upstream recorded [at 1:1]",
        );
        assert!(evaluate(&case, &catalog, None).reason.is_some());
        assert_eq!(evaluate(&case, &catalog, Some(&ours)).reason, None);
        let other = "ERROR: Syntax error: Unexpected keyword ON [at 1:58]";
        assert!(evaluate(&case, &catalog, Some(other)).reason.is_some());
    }

    #[test]
    #[should_panic(expected = "may only displace a recorded SYNTAX ERROR")]
    fn a_measured_syntax_error_cannot_replace_a_recorded_tree() {
        let error = "ERROR: Syntax error: x [at 1:1]";
        evaluate(
            &case("select 1", "QueryStmt"),
            &sample_catalog(),
            Some(error),
        );
    }

    #[test]
    fn a_driver_option_explains_only_the_differences_it_can_make() {
        let catalog = sample_catalog();
        let reason = |sql: &str, recorded: &str, options: &[&'static str]| {
            let mut case = case(sql, recorded);
            case.config.unreproducible_options = options.iter().copied().collect();
            evaluate(&case, &catalog, None).reason
        };
        let name = "select no_such_name";
        let answered = "ERROR: Unrecognized name: no_such_name [at 1:8]";
        let message = "ERROR: Something else entirely [at 1:8]";
        let position = "ERROR: Unrecognized name: no_such_name [at 1:9]";
        for option in [
            "debug_string_linear_mode",
            "debug_string_use_box_glyphs",
            "parse_location_record_type",
            "use_constant_evaluator",
        ] {
            let explained = |by: &[&str], reason| {
                Some(if by.contains(&option) {
                    Reason::UnmodelledContext
                } else {
                    reason
                })
            };
            let any = ["use_constant_evaluator"];
            let positions = ["parse_location_record_type", "use_constant_evaluator"];
            assert_eq!(reason(name, answered, &[option]), None);
            assert_eq!(
                reason(name, message, &[option]),
                explained(&any, Reason::WrongErrorMessage),
            );
            assert_eq!(
                reason(name, position, &[option]),
                explained(&positions, Reason::WrongErrorPosition),
            );
            assert_eq!(
                reason(name, "QueryStmt", &[option]),
                explained(&any, Reason::NoTree)
            );
            assert_eq!(
                reason("select 1", message, &[option]),
                explained(&any, Reason::NoError)
            );
            assert_eq!(
                reason("select 1", "QueryStmt", &[option]),
                Some(Reason::UnmodelledContext),
            );
            assert_eq!(
                reason("EXECUTE IMMEDIATE 'select 1'", message, &[option]),
                Some(Reason::UnsupportedButRejected),
            );
        }
        assert_eq!(
            reason("select 1", "QueryStmt", &[]),
            Some(Reason::WrongTree)
        );
    }

    #[test]
    fn a_shared_column_id_sequence_explains_different_ids() {
        let catalog = sample_catalog();
        let tree = answer(Mode::Statement, "select 1 as x", &catalog);
        let mut case = case("select 1 as x", &tree.trim_end().replace("#1", "#7"));
        case.config.shared_column_id_sequence = true;
        let reason = evaluate(&case, &catalog, None).reason;
        assert_eq!(reason, Some(Reason::SharedColumnIdSequence));
    }

    #[test]
    fn a_missing_table_is_a_gap_only_where_the_fixture_lists_it() {
        let catalog = sample_catalog();
        let reason = |sql, recorded| evaluate(&case(sql, recorded), &catalog, None).reason;
        let error = "ERROR: something upstream said [at 1:1]";
        assert_eq!(
            reason("select 1 from TableWithGeneratedColumn", error),
            Some(Reason::CatalogGap),
        );
        let sql = "select 1 from KeyValue kv, kv";
        assert_eq!(reason(sql, error), Some(Reason::NotATableName));
        let ours = answer(Mode::Statement, sql, &catalog);
        assert!(ours.starts_with("ERROR: Table not found: kv"), "{ours}");
        assert_eq!(reason(sql, &ours), None);
    }

    #[test]
    fn a_setting_no_run_reproduces_answers_before_the_comparison() {
        let reason = |set: fn(&mut corpus::Config)| {
            let mut case = case("select 1", "QueryStmt");
            set(&mut case.config);
            evaluate(&case, &sample_catalog(), None).reason
        };
        assert_eq!(
            reason(|config| config.ddl_pseudo_column_callback = true),
            Some(Reason::DdlPseudoColumns),
        );
        assert_eq!(
            reason(|config| config.use_database = "OtherCatalog".to_owned()),
            Some(Reason::ForeignCatalog),
        );
        assert_eq!(
            reason(|config| config.prepares_database = true),
            Some(Reason::ForeignCatalog),
        );
        assert_eq!(
            reason(|config| _ = config.other_context.insert("a context")),
            Some(Reason::UnmodelledContext),
        );
    }
}
