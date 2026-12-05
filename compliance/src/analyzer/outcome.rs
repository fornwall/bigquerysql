use crate::analyzer::corpus::{self, Case, Expected, Mode, ParameterMode};
use crate::analyzer::ddl_pseudo_columns;
use crate::harness::all_variants::enum_with_all;
use crate::harness::outcome::ErrorMismatch;
pub use crate::harness::outcome::Reach;
use crate::reference::catalog::Blocker;
use crate::reference::dump::{upstream_debug_string, upstream_expression_debug_string};
use crate::reference::parameters;
use bigquerysql as fe;
use bigquerysql::{
    AnalyzeOptions, Catalog, Error, ParsedIn, QueryParameters, TemporaryTableHolder, Type,
    to_identifier_literal,
};
#[cfg(test)]
use bigquerysql::{EnumType, EnumValue, SimpleCatalog};

fn options_for(case: &Case) -> AnalyzeOptions {
    AnalyzeOptions::default()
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
            let analysis = fe::analyze_expression(
                ParsedIn::new(&expression, &case.sql),
                catalog,
                &options_for(case),
                fe::ExpressionContext::Standalone,
                None,
            )?;
            let mut out = upstream_expression_debug_string(analysis.expression());
            for warning in analysis.deprecation_warnings() {
                out.push_str("\n\nDEPRECATION WARNING:\n");
                out.push_str(&warning.caret_string(&case.sql));
            }
            Ok(out)
        }
        Mode::Type => {
            analyze_type_text(&case.sql, catalog).map(|ty| type_name_with_reparse(&ty, catalog))
        }
        Mode::MeasureExpression => Err(Error::Unsupported {
            feature: "mode=measure_expression (no analyzer entry point for a measure expression)"
                .into(),
        }),
    }
}

fn analyze_type_text(sql: &str, catalog: &dyn Catalog) -> Result<fe::AnalyzedType, Error> {
    let ty = fe::parse_type(sql)?;
    fe::analyze_type(ParsedIn::new(&ty, sql), catalog)
}

fn analyze_multi(case: &Case, catalog: &dyn Catalog) -> Result<String, Error> {
    let options = options_for(case);
    let mut rendered: Vec<String> = Vec::new();
    for analysis in fe::analyze_statements_with(&case.sql, catalog, &options) {
        let answer = analysis.map(|analysis| render(&analysis, &case.sql));
        match answer {
            Ok(dump) => rendered.push(dump.trim_end_matches('\n').to_string()),
            Err(e @ Error::Unsupported { .. }) => return Err(e),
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
    let mut out = upstream_debug_string(analysis.statement());
    for warning in analysis.deprecation_warnings() {
        out.push_str("\n\nDEPRECATION WARNING:\n");
        out.push_str(&warning.caret_string(sql));
    }
    out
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
    parameters: &fe::TypeParameterTree,
    collation: &fe::Collation,
) -> String {
    let child = |ty: &Type, index: usize| {
        let empty = fe::TypeParameterTree::default();
        let parameters = parameters.children.get(index).unwrap_or(&empty);
        let collation = match collation {
            fe::Collation::Children(children) => children.get(index),
            _ => None,
        }
        .unwrap_or(&fe::Collation::Unspecified);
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
        fe::TypeParameters::Unwritten => {}
        fe::TypeParameters::StringLength(length) => {
            out.push_str(&format!("({})", parameter_bound_string(length)));
        }
        fe::TypeParameters::NumericDigits { precision, scale } => {
            out.push_str(&format!("({}, {scale})", parameter_bound_string(precision)));
        }
    }
    if let Some(name) = collation.scalar_name() {
        out.push_str(&format!(" COLLATE '{name}'"));
    }
    out
}

fn parameter_bound_string(bound: fe::ParameterBound) -> String {
    match bound {
        fe::ParameterBound::Written(value) => value.to_string(),
        fe::ParameterBound::MaxKeyword => "MAX".to_string(),
    }
}

fn type_modifiers_string(analyzed: &fe::AnalyzedType) -> String {
    fn parameters_string(parameters: &fe::TypeParameterTree) -> Option<String> {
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

#[test]
fn a_standalone_type_is_spelled_the_way_handle_one_type_prints_it() {
    let catalog = crate::reference::catalog::sample_catalog();
    let spelled = |sql: &str| {
        analyze_type_text(sql, &catalog)
            .map_or_else(|e| e.upstream_string(), |ty| type_name_string(&ty))
    };

    let got: Vec<String> = [
        "ByTeS",
        "float64",
        "struct<x int64, string>",
        "array<struct<`select` float64>>",
    ]
    .iter()
    .map(|sql| spelled(sql))
    .collect();
    assert_eq!(
        got,
        [
            "BYTES",
            "DOUBLE",
            "STRUCT<x INT64, STRING>",
            "ARRAY<STRUCT<`select` DOUBLE>>",
        ],
        "`run_analyzer_test.cc`'s HandleOneType prints \
         `type->TypeNameWithModifiers(type_modifiers, PRODUCT_INTERNAL)`, which is neither this \
         crate's `Display` — FLOAT64 for a double, and STRUCT field names left unquoted — nor \
         `Type::debug_string`, which spells the DATE_TIME_PART pseudo-enum \
         `ENUM<googlesql.functions.DateTimestampPart>` where a type name spells it \
         DATE_TIME_PART",
    );

    let enum_type =
        Type::Enum(EnumType::from_proto("pkg.TestEnum", vec![EnumValue::new("ZERO", 0)]).into());
    let with_enum = SimpleCatalog::new().with_type(["TestEnum"], enum_type);
    assert_eq!(
        analyze_type_text("array<TestEnum>", &with_enum).map(|ty| type_name_string(&ty)),
        Ok("ARRAY<`pkg.TestEnum`>".to_string()),
        "an enum's type name is its descriptor path through `to_identifier_literal`, which is \
         what `ARRAY<googlesql_test.TestEnum>` records as ARRAY<`googlesql_test.TestEnum`>",
    );
}

#[test]
fn a_type_root_answers_with_the_reparse_section_handle_one_type_would_record() {
    let catalog = crate::reference::catalog::sample_catalog();
    let answered = |sql: &str| {
        let mut case = a_syntax_error_case(sql, "ERROR: unread [at 1:1]");
        case.mode = Mode::Type;
        analyze_case(&case, &catalog)
    };

    assert_eq!(
        answered("int64"),
        Ok("INT64".to_string()),
        "a spelling that reads back as the same type stays one output section, as upstream's \
         HandleOneType leaves it",
    );
    assert_eq!(
        answered("float64"),
        Ok(format!(
            "DOUBLE{}FAILED reparsing type->DebugString: Type not found: DOUBLE [at 1:1]",
            corpus::SECTION_SEPARATOR,
        )),
        "run_analyzer_test.cc:1231-1250 re-parses the spelling it just printed and `AddTestOutput`s \
         a FAILED section when that does not give the same type back.",
    );

    let enum_type =
        Type::Enum(EnumType::from_proto("pkg.TestEnum", vec![EnumValue::new("ZERO", 0)]).into());
    let reparsing_to_another_type = SimpleCatalog::new()
        .with_type(["TestEnum"], enum_type)
        .with_type(["pkg.TestEnum"], Type::Int64);
    let mut case = a_syntax_error_case("TestEnum", "ERROR: unread [at 1:1]");
    case.mode = Mode::Type;
    assert_eq!(
        analyze_case(&case, &reparsing_to_another_type),
        Ok(format!(
            "`pkg.TestEnum`{}{DIFFERENT_TYPE_ON_REPARSING}INT64",
            corpus::SECTION_SEPARATOR,
        )),
        "run_analyzer_test.cc:1243-1246 renders the re-parsed type with \
         `reparsed_type->DebugString()`, which spells a simple type as \
         `TypeKindToString(kind, PRODUCT_INTERNAL)` — INT64, where Rust's `Debug` would \
         write `Int64` and a struct or enum would be further apart still. \
         `Type::debug_string` is this crate's port of upstream's `Type::DebugString`, and is \
         the renderer this branch shares rather than spelling types a second way",
    );
}

#[test]
fn standalone_type_modifiers_round_trip_at_each_composite_child() {
    let catalog = crate::reference::catalog::sample_catalog();
    for (sql, expected) in [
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
    ] {
        let analyzed = analyze_type_text(sql, &catalog).expect("type resolves");
        assert_eq!(
            type_name_with_reparse(&analyzed, &catalog),
            expected,
            "{sql}"
        );
    }
}

#[test]
fn standalone_expressions_render_the_expression_and_resolve_in_scalar_context() {
    let catalog = crate::reference::catalog::sample_catalog();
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
        let mut case = a_syntax_error_case(sql, "ERROR: unread [at 1:1]");
        case.mode = Mode::Expression;
        let answer = analyze_case(&case, &catalog).unwrap_or_else(|e| e.upstream_string());
        assert_eq!(answer, expected, "{sql}");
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

enum_with_all! {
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
            Reason::Unsupported => "Unsupported (not ported yet)",
            Reason::UnsupportedButRejected => {
                "Unsupported claimed, but the input is rejected (nothing to port)"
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

    pub fn reach(self) -> Reach {
        match self {
            Reason::NoExpectedOutput => Reach::Never,
            Reason::ForeignCatalog => Reach::Never,
            Reason::ReservedKeywordBigQueryLacks => Reach::Never,
            Reason::InapplicableConfiguration => Reach::Never,
            Reason::CatalogObjectTypeBigQueryLacks => Reach::Never,
            Reason::CatalogObjectCapabilityBigQueryLacks => Reach::Never,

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
            | Reason::WrongError => Reach::Port,
        }
    }
}

#[test]
fn the_only_unreachable_reasons_are_those_with_nothing_to_meet() {
    let unreachable: Vec<_> = Reason::ALL
        .iter()
        .copied()
        .filter(|r| r.reach() == Reach::Never)
        .map(Reason::label)
        .collect();
    assert_eq!(
        unreachable,
        [
            "no expected output recorded",
            "recorded against another catalog (use_database)",
            "recorded with a keyword reserved that BigQuery does not reserve",
            "recorded with an analyzer configuration BigQuery does not expose",
            "recorded over a sample-catalog object typed with something BigQuery does not have",
            "recorded over a sample-catalog object with a catalog capability BigQuery has no \
             counterpart for",
        ],
        "the last four could be mistaken for overrides: their SQL, driver configuration, or \
         required catalog object makes the recorded expectation inapplicable to BigQuery. \
         No service expectation is substituted, so the result is ignored rather than passing. \
         The last two are the larger claims and the ones to re-read before \
         growing this list, and they are two claims rather than one because they are argued \
         differently. A PROTO, ENUM or MAP *column* or constant is not a fixture gap that work \
         would close, because BigQuery has no such SQL type to model it with. A *capability* — \
         `Table::ColumnListMode`, or a catalog path to a constant — has no SQL surface for a dry \
         run to name at all, so it is argued from what it makes a query produce: upstream's ROW, \
         which the service answers `Type not found: `ROW`` to, or a value reached by a path that \
         names no column, range variable, parameter or script variable. Both verdicts live with \
         the object in `crate::reference::catalog`'s `Blocker`, never here",
    );
}

#[test]
fn a_comparison_is_the_ports_to_fix_with_one_named_exception() {
    for reason in Reason::ALL.iter().copied() {
        if crate::analyzer::applicability::is_a_comparison(reason) {
            let expected = match reason {
                Reason::SharedColumnIdSequence => Reach::Harness,
                _ => Reach::Port,
            };
            assert_eq!(reason.reach(), expected, "{}", reason.label());
        }
    }
}

pub type Evaluation = crate::harness::outcome::Evaluation<Reason>;

pub const RESOLVED_SUCCESSFULLY: &str = "(resolved successfully)";

pub fn evaluate(case: &Case, catalog: &dyn Catalog, override_line: Option<&str>) -> Evaluation {
    let mut evaluation = evaluate_against_recording(case, catalog, override_line);
    if evaluation
        .reason
        .is_none_or(|reason| reason.reach() != Reach::Never)
        && let Some(why) =
            super::value_table_targets::bigquery_cannot_pose(case, catalog, override_line.is_some())
    {
        evaluation.reason = Some(Reason::CatalogObjectCapabilityBigQueryLacks);
        evaluation.actual = why;
        return evaluation;
    }
    if evaluation
        .reason
        .is_none_or(|reason| reason.reach() != Reach::Never)
        && let Some((reason, why)) = super::tables_looked_up_first::bigquery_cannot_pose(
            case,
            catalog,
            override_line.is_some(),
        )
    {
        evaluation.reason = Some(reason);
        evaluation.actual = why;
        return evaluation;
    }
    if let Some(why) = super::options_context::inapplicable(case, &evaluation) {
        evaluation.reason = Some(Reason::InapplicableConfiguration);
        evaluation.actual = format!("{}\n\n({why})", evaluation.actual);
        return evaluation;
    }
    if evaluation
        .reason
        .is_some_and(crate::analyzer::applicability::is_a_comparison)
        && let Some(option) = case
            .config
            .unreproducible_options
            .iter()
            .find(|option| can_explain(option, &evaluation))
        && !crate::analyzer::applicability::plain_index_refusal_precedes_duplicate_option_context(
            case,
            &evaluation,
        )
        && !crate::analyzer::applicability::like_fixture_refusal_precedes_pruning_context(
            case,
            &evaluation,
        )
        && !super::options_context::statement_kind_refusal_precedes_duplicate_option_context(
            case,
            &evaluation,
        )
        && !crate::analyzer::applicability::graph_ddl_refusal_precedes_annotation_context(
            case,
            &evaluation,
        )
        && !crate::analyzer::applicability::feature_gate_precedes_pruning_context(case, &evaluation)
        && !super::option_names::unknown_option_precedes_duplicate_option_context(case, &evaluation)
    {
        evaluation.reason = Some(Reason::UnmodelledContext);
        evaluation.actual = format!(
            "{}\n\n(recorded under [{option}], a setting this crate has no \
             counterpart for)",
            evaluation.actual,
        );
    }
    evaluation
}

const TREE_DIFFERENCES: &[Reason] = &[Reason::WrongTree, Reason::SharedColumnIdSequence];

/// Driver options with a bounded effect on an answer, and the differences each can explain.
/// `DebugStringConfig`'s two only change how run_analyzer_test.cc renders a resolved tree.
/// parse_location_record_type also adds resolved_node.cc's `parse_location` field, and the
/// locations it records can move an error: an option's location exists only under it
/// (resolver.cc:1033), and the MATCH_RECOGNIZE option refusal (resolver_query.cc:13551-13553)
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

fn can_explain(option: &str, evaluation: &Evaluation) -> bool {
    BOUNDED_OPTIONS
        .iter()
        .find(|(name, _)| *name == option)
        .is_none_or(|(_, explains)| {
            evaluation
                .reason
                .is_some_and(|reason| explains.contains(&reason))
        })
}

fn evaluate_against_recording(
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
                    if crate::analyzer::expectations::recording_allows_syntax_evidence(line)),
                "an override may only displace a recorded SYNTAX ERROR or DELETE USING \
                 resolver gate, and {} records something else",
                case.key(),
            );
            assert!(
                line.starts_with(crate::analyzer::expectations::SYNTAX_ERROR_PREFIX),
                "an override line must itself be a syntax error, got {line:?}",
            );
            overridden = Expected::error(line);
            &overridden
        }
    };
    let expected_text = match expected {
        Expected::Tree(tree) => tree.clone(),
        Expected::Error { line, .. } => line.clone(),
    };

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
    if case.config.ddl_pseudo_column_mode == ddl_pseudo_columns::Mode::Callback {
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
        (Err(Error::Unsupported { feature }), expected) => fail(
            match expected {
                Expected::Tree(_) => Reason::Unsupported,
                Expected::Error { .. } => Reason::UnsupportedButRejected,
            },
            expected_text,
            format!("Unsupported: {feature}"),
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
                    match crate::harness::outcome::classify_error(
                        &got,
                        message,
                        position.as_deref(),
                    ) {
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

#[test]
fn a_missing_object_is_the_fixtures_only_when_its_own_list_declines_it() {
    let of = |error: &str| {
        let missing = missing_catalog_object(error).expect("a `NOT_FOUND` sentence");
        (
            missing.reason,
            missing.is_the_fixtures(),
            missing.worklist_key(),
        )
    };
    assert_eq!(
        of("ERROR: Not found: Property graph aml_dml"),
        (
            Reason::PropertyGraphGap,
            true,
            "property graph aml_dml".to_string()
        ),
    );
    assert_eq!(
        of("ERROR: Not found: Property graph aml_dynamic"),
        (
            Reason::CatalogObjectCapabilityBigQueryLacks,
            true,
            "property graph aml_dynamic".to_string()
        ),
        "BigQuery refuses the DYNAMIC LABEL and DYNAMIC PROPERTIES `aml_dynamic` is defined by",
    );
    assert_eq!(
        of("ERROR: Not found: Property graph amt"),
        (
            Reason::PropertyGraphGap,
            false,
            "property graph amt".to_string()
        ),
        "GoogleSQL reports `amt` missing itself, so our answer is being compared with \
         upstream's and belongs to the port",
    );
    assert_eq!(
        of("ERROR: Table not found: NoSuchTable; Did you mean SuchTable? [at 1:7]").2,
        "table NoSuchTable".to_string(),
        "a name has to be read out of a message that carries a suggestion clause, or a \
         declined name spelled with one would silently stop matching its list",
    );
    assert!(
        !of("ERROR: Table-valued function not found: vector_search [at 1:15]").1,
        "vector_search is a GoogleSQL builtin TVF, not a sample-catalog one",
    );
    assert_eq!(
        of("ERROR: Function not found: fn_array_filter [at 1:8]"),
        (
            Reason::FunctionGap,
            true,
            "function fn_array_filter".to_string()
        ),
        "fn_array_filter's lambda argument has a BigQuery counterpart in ARRAY_TRANSFORM's \
         `FUNCTION<T1->T2>` (`crate::reference::catalog`'s `LAMBDA_SIGNATURE`), so its cases \
         stay on the fixture worklist",
    );
    assert_eq!(
        of(
            "ERROR: Table-valued function not found: tvf_relation_arg_scalar_arg_named_lambda \
            [at 2:9]"
        ),
        (
            Reason::CatalogObjectCapabilityBigQueryLacks,
            true,
            "table-valued function tvf_relation_arg_scalar_arg_named_lambda".to_string()
        ),
        "no BigQuery table-valued function can take a lambda (`TVF_LAMBDA_ARGUMENT`)",
    );
    assert_eq!(
        of("ERROR: Function not found: nested_catalog.fn_for_argument_alias [at 1:8]"),
        (
            Reason::CatalogObjectCapabilityBigQueryLacks,
            true,
            "function nested_catalog.fn_for_argument_alias".to_string()
        ),
        "a function is declined by the whole path the query wrote, so the nested-catalog \
         copy of fn_for_argument_alias needs its own row",
    );
    assert!(
        !of("ERROR: Function not found: MAP_GET [at 1:8]").1,
        "MAP_GET is a builtin this port has not ported, and stays charged to it",
    );
    assert_eq!(
        of("ERROR: Type not found: googlesql_test.TestEnum [at 1:21]"),
        (
            Reason::CatalogObjectTypeBigQueryLacks,
            true,
            "type googlesql_test.TestEnum".to_string()
        ),
        "the sample-catalog enum has no BigQuery counterpart: BigQuery rejects ENUM with \
         `Syntax error: Unexpected keyword ENUM`",
    );
    assert_eq!(
        of("ERROR: Table not found: KeyValueFindOnly [at 2:6]"),
        (
            Reason::CatalogObjectCapabilityBigQueryLacks,
            true,
            "table KeyValueFindOnly".to_string()
        ),
        "the second out-of-reach blocker, and the one that cannot be read off the object's columns: \
         KeyValueFindOnly is INT64/STRING like KeyValue beside it, and what has no BigQuery \
         counterpart is its `Table::ColumnListMode`.",
    );
    assert_eq!(
        of(
            "ERROR: Type not found: googlesql_test.TestApproxDistanceFunctionOptionsProto [at 1:12]"
        ),
        (
            Reason::CatalogObjectTypeBigQueryLacks,
            true,
            "type googlesql_test.TestApproxDistanceFunctionOptionsProto".to_string()
        ),
    );
    assert_eq!(
        of("ERROR: Table not found: KeyValue [at 2:6]"),
        (Reason::CatalogGap, false, "table KeyValue".to_string()),
        "the control for the row above: KeyValue *is* supplied and so is declined by nothing, so \
         this funnel hands back its default reason with `is_the_fixtures()` false, and \
         `evaluate_against_recording` turns that pair into `NotATableName` — the port failing to \
         find a table it has. A blocker only ever *replaces* that default",
    );
    assert_eq!(
        of("ERROR: Type not found: DeclInt [at 1:21]"),
        (Reason::TypeGap, true, "type DeclInt".to_string()),
        "the control for the enum row above: DeclInt is a declarative type the sample catalog \
         builds out of INT64, nothing BigQuery has no name for, so it stays a worklist row rather \
         than leaving the denominator with the protos and enums.",
    );
    assert_eq!(
        of("ERROR: Type not found: `googlesql_test.TestEnum` [at 1:21]").2,
        "type googlesql_test.TestEnum".to_string(),
        "the name is spelled back through `AstPathExpression::to_sql`, so the same sample-catalog \
         object arrives quoted when the query wrote it as one backticked identifier and unquoted \
         when it wrote it as a dotted path; matching on the quoted form would split one object's \
         cases across two worklist rows and leave half of them charged to the port",
    );
    assert!(
        !of("ERROR: Type not found: int32 [at 1:18]").1,
        "int32 is a type name PRODUCT_INTERNAL spells and PRODUCT_EXTERNAL does not; the \
         sample catalog supplies nothing under that name, so declining it would book the \
         product-mode axis as fixture debt",
    );
    assert!(
        !of("ERROR: Type not found: VECTOR [at 1:18]").1,
        "VECTOR is a builtin type name, registered by upstream's own type factory rather than \
         by sample_catalog_impl.cc, so its cases stay charged to the port",
    );
    assert_eq!(
        of("ERROR: Model not found: randommodel [at 2:27]"),
        (Reason::ModelGap, false, "model randommodel".to_string()),
        "the fixture supplies every sample-catalog model and connection, so no model or \
         connection name is declined and `is_the_fixtures()` is false for every one of them. \
         The arm still earns its place: without it a `Model not found` answer is invisible \
         in every worklist, absorbed into `wrong error message`, where with it an unsupplied \
         name shows up among the unresolved names counted as port failures, with `model` as \
         its noun",
    );
    assert_eq!(
        of("ERROR: Connection not found: nested_catalog.connection2 [at 2:16]"),
        (
            Reason::ConnectionGap,
            false,
            "connection nested_catalog.connection2".to_string()
        ),
        "a connection is written as the whole path the query spelled",
    );
    assert_eq!(
        of("ERROR: Unrecognized name: JSON_ENUM [at 1:62]"),
        (
            Reason::CatalogObjectTypeBigQueryLacks,
            true,
            "name JSON_ENUM".to_string()
        ),
        "JSON_ENUM is an ENUM-typed sample-catalog constant, and no BigQuery value is an ENUM",
    );
    assert_eq!(
        of("ERROR: Unrecognized name: nested_catalog [at 1:8]"),
        (
            Reason::CatalogObjectCapabilityBigQueryLacks,
            true,
            "name nested_catalog".to_string()
        ),
        "the answer names only the first name of `nested_catalog.TestConstantBool`, a catalog \
         path to a constant, which no BigQuery expression can spell",
    );
    for (answer, why) in [
        (
            "ERROR: Unrecognized name: TestConstantInt64 [at 1:8]",
            "an INT64 constant is what the port resolves a BigQuery script variable as, so its \
             cases are fixture work and stay compared",
        ),
        (
            "ERROR: Unrecognized name: Key [at 1:8]",
            "`Unrecognized name` reports columns too, so an undeclined name is no catalog object",
        ),
    ] {
        assert!(missing_catalog_object(answer).is_none(), "{why}");
    }
}

#[test]
fn a_declined_constant_counts_only_where_the_recording_shows_upstream_resolving_it() {
    let resolved = |ours: &str, recorded: &str, sql: &str| {
        let recorded = match recorded.strip_prefix("ERROR: ") {
            Some(_) => Expected::error(recorded),
            None => Expected::Tree(recorded.to_string()),
        };
        missing_catalog_object(ours)
            .expect("a `NOT_FOUND` sentence")
            .upstream_resolved(&recorded, sql)
    };
    let ours = "ERROR: Unrecognized name: nested_catalog [at 1:8]";
    assert!(resolved(
        ours,
        "| +-TestConstantBool#1 := Constant(nested_catalog.TestConstantBool, type=BOOL, \
         value=false)",
        "SELECT nested_catalog.TestConstantBool;",
    ));
    assert!(
        !resolved(
            ours,
            "| +-nested_catalog.TestConstantBool#2 AS TestConstantBool [INT64]",
            "SELECT nested_catalog.TestConstantBool\nFROM (\n  SELECT 0 AS TestConstantBool\n) AS \
             nested_catalog",
        ),
        "constant.test names a range variable nested_catalog, and upstream reads its column: an \
         answer that loses the range variable is the port's to fix",
    );
    assert!(
        !resolved(
            ours,
            "| +-KnownConstant#1 := Constant(nested_catalog_with_constant.KnownConstant, \
             type=BOOL, value=false)",
            "SELECT nested_catalog_with_constant.KnownConstant;",
        ),
        "a constant whose name only starts with the declined one is not reached through it",
    );
    assert!(
        resolved(
            ours,
            "ERROR: Unrecognized name: nested_catalog.TestConstantBol; Did you mean \
             nested_catalog.TestConstantBool? [at 1:8]",
            "SELECT nested_catalog.TestConstantBol",
        ),
        "upstream looks the whole path up among the sub-catalog's constants",
    );
    assert!(resolved(
        "ERROR: Unrecognized name: JSON_ENUM [at 1:62]",
        "ERROR: No matching signature for aggregate operator SUM in DIFFERENTIAL_PRIVACY context \
         for argument types: INT64, DIFFERENTIAL_PRIVACY_REPORT_FORMAT [at 1:34]",
        "select with differential_privacy sum(int64, report_format => JSON_ENUM)\nfrom \
         SimpleTypesWithAnonymizationUid;",
    ));
    assert!(
        !resolved(
            "ERROR: Unrecognized name: nested_catalog_with_constant [at 1:8]",
            "ERROR: Unrecognized name: nested_catalog_with_constant; Did you mean \
             nested_catalog_with_catalog? [at 1:8]",
            "SELECT nested_catalog_with_constant;",
        ),
        "upstream does not find the name either, and suggests a one-name constant, as it does \
         for constant.test's TestCoonstantInt65",
    );
    assert!(
        !resolved(
            ours,
            "ERROR: Table-valued function TVF_ONE_RELATION_ARG_WITH_FIXED_OUTPUT argument 1 must \
             be a relation (i.e. table subquery) [at 3:45]",
            "with nested_catalog as (select true as val)\nselect mytvf.column_bool\nfrom \
             tvf_one_relation_arg_with_fixed_output(nested_catalog.KeyValue) as mytvf",
        ),
        "tvf_relation_args.test names a WITH query nested_catalog, so the statement writes the \
         name twice and an error cannot say which one upstream read",
    );
    assert!(
        resolved(
            "ERROR: Table not found: KeyValueFindOnly [at 2:6]",
            "QueryStmt",
            "select 1",
        ),
        "a table name is never a column, so its sentence needs no showing",
    );
}

#[cfg(test)]
fn is_name_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_'
}

#[cfg(test)]
fn opening_string_quote(rest: &[u8]) -> Option<&'static [u8]> {
    [
        b"'''".as_slice(),
        b"\"\"\"".as_slice(),
        b"'".as_slice(),
        b"\"".as_slice(),
    ]
    .into_iter()
    .find(|quote| rest.starts_with(quote))
}

#[cfg(test)]
fn names_a_query_could_write(sql: &str) -> String {
    let bytes = sql.as_bytes();
    let mut kept: Vec<u8> = Vec::with_capacity(bytes.len());
    let mut at = 0;
    while at < bytes.len() {
        let rest = &bytes[at..];
        if rest.starts_with(b"--") || rest[0] == b'#' {
            while at < bytes.len() && bytes[at] != b'\n' {
                at += 1;
            }
            kept.push(b'\n');
        } else if rest.starts_with(b"/*") {
            at += 2;
            while at < bytes.len() && !bytes[at..].starts_with(b"*/") {
                at += 1;
            }
            at = bytes.len().min(at + 2);
            kept.push(b' ');
        } else if rest[0] == b'`' {
            at += 1;
            while at < bytes.len() && bytes[at] != b'`' {
                if bytes[at] == b'\\' && at + 1 < bytes.len() {
                    at += 1;
                }
                kept.push(bytes[at]);
                at += 1;
            }
            at = bytes.len().min(at + 1);
        } else if let Some(quote) = opening_string_quote(rest) {
            at += quote.len();
            while at < bytes.len() && !bytes[at..].starts_with(quote) {
                at += usize::from(bytes[at] == b'\\') + 1;
            }
            at = bytes.len().min(at + quote.len());
            kept.push(b' ');
        } else {
            kept.push(bytes[at]);
            at += 1;
        }
    }
    String::from_utf8_lossy(&kept).to_ascii_lowercase()
}

#[cfg(test)]
fn corpus_identifier_runs(cases: &[Case]) -> std::collections::BTreeSet<String> {
    let mut runs = std::collections::BTreeSet::new();
    for case in cases {
        let written = names_a_query_could_write(&case.sql);
        for run in written.split(|c: char| !is_name_char(c) && c != '.') {
            if !run.is_empty() {
                runs.insert(run.to_string());
            }
        }
    }
    runs
}

#[cfg(test)]
fn run_writes_name(run: &str, name: &str, a_dotted_prefix_is_stripped: bool) -> bool {
    let ends_the_name = |side: Option<char>| !side.is_some_and(|c| is_name_char(c) || c == '.');
    let starts_the_name = |side: Option<char>| match side {
        Some('.') => a_dotted_prefix_is_stripped,
        other => ends_the_name(other),
    };
    run.match_indices(name).any(|(at, _)| {
        starts_the_name(run[..at].chars().next_back())
            && ends_the_name(run[at + name.len()..].chars().next())
    })
}

#[test]
fn comments_and_literals_are_not_names_a_query_writes() {
    let written = |sql: &str| names_a_query_could_write(sql).replace(['\n', ' '], "");
    assert_eq!(
        written("select 1 -- from KeyValueNested\nfrom t"),
        "select1fromt",
        "a `--` comment runs to the end of the line and the name inside it is not one the query \
         hands to any lookup.",
    );
    assert_eq!(
        written("select 1 # from KeyValueNested\nfrom t"),
        "select1fromt",
        "`#` is the other line-comment marker, and the corpus's own `#` lines are stripped \
         only at a case's outer edges (`corpus_format::strip_leading_comments`), so an \
         inline one reaches here",
    );
    assert_eq!(
        written("select /* from KeyValueNested */ 1"),
        "select1",
        "a `/* */` comment does not nest and ends at the first `*/`",
    );
    assert_eq!(
        written("select 'from KeyValueNested', \"\"\"from Place\"\"\" from t"),
        "select,fromt",
        "a name inside a string literal is data, not a name; the triple-quoted form has to \
         be recognised before the single-quoted one or its body leaks out",
    );
    assert_eq!(
        written("select 1 from `KeyValue`"),
        "select1fromkeyvalue",
        "a backquoted identifier is a name the query writes, so its content is kept where a \
         string literal's is dropped — the two are one character apart in the source",
    );
    assert_eq!(
        written("select 'it\\'s' from t"),
        "selectfromt",
        "a backslash escapes the delimiter inside a literal, or the rest of the statement \
         would be swallowed as string body and its real names lost",
    );
}

#[test]
fn every_declined_name_is_one_the_corpus_writes() {
    let cases = corpus::read(&crate::analyzer::testdata_dir());
    let runs = corpus_identifier_runs(&cases);
    let unwritten: Vec<String> = NOT_FOUND
        .iter()
        .flat_map(|kind| {
            kind.omissions.iter().filter_map(|omission| {
                let name = &omission.name;
                let lowered = name.to_ascii_lowercase();
                (!runs.iter().any(|run| {
                    run_writes_name(run, &lowered, kind.reason == Some(Reason::FunctionGap))
                }))
                .then(|| format!("  {} {name}", kind.noun))
            })
        })
        .collect();
    assert!(
        unwritten.is_empty(),
        "{} declined names are absent from the corpus. Remove them or identify a case:\n{}\n\
         This lexical check ignores comments and string literals, preserves quoted names, \
         and permits a stripped prefix only for functions. It does not prove lookup \
         reachability or distinguish catalog names from columns. Names containing \
         characters outside [A-Za-z0-9_.] and directive-only references need separate review.",
        unwritten.len(),
        unwritten.join("\n"),
    );
}

#[test]
fn a_sample_catalog_model_or_connection_resolves_against_the_fixture() {
    let catalog = crate::reference::catalog::sample_catalog();
    let answered = |sql: &str| {
        let case = a_syntax_error_case(sql, "ERROR: unread [at 1:1]");
        analyze_case(&case, &catalog)
            .err()
            .map_or_default(|e| e.upstream_string())
    };
    let names_a_missing_model_or_connection = |answer: &str| {
        answer.starts_with("ERROR: Model not found: ")
            || answer.starts_with("ERROR: Connection not found: ")
    };
    for sql in [
        "SELECT * FROM tvf_one_connection_arg_with_fixed_output(connection connection1)",
        "SELECT * FROM tvf_one_connection_arg_with_fixed_output(\n    \
         connection nested_catalog.NestedConnection)",
        "SELECT * FROM tvf_one_connection_arg_with_fixed_output(\n    \
         connection nested_catalog.connection2)",
        "select * from tvf_one_relation_arg_with_fixed_output(connection connection1)",
        "SELECT double, string FROM tvf_one_relation_one_model_arg_with_fixed_output(\n    \
         table keyvalue, model OneDoubleOneStringModel)",
        "SELECT * FROM tvf_one_relation_one_model_arg_with_fixed_output(\n    \
         table keyvalue, model onedoubletwooutputmodel)",
        "SELECT * FROM tvf_one_relation_one_model_arg_with_fixed_output(\n    \
         model onedoubletwooutputmodel, model onedoubletwooutputmodel)",
    ] {
        let answer = answered(sql);
        assert!(
            !names_a_missing_model_or_connection(&answer),
            "the fixture must supply the sample-catalog model and connection names so these \
             cases test TVF resolution. Answer: {answer}",
        );
    }
    for sql in [
        "SELECT * FROM tvf_one_connection_arg_with_fixed_output(connection connection2)",
        "SELECT * FROM tvf_one_connection_arg_with_fixed_output(connection connection3)",
        "SELECT * FROM tvf_one_connection_arg_with_fixed_output(connection NestedConnection)",
        "SELECT * FROM tvf_one_connection_arg_with_fixed_output(\n    \
         connection nested_catalog.connection1)",
        "SELECT * FROM tvf_one_connection_arg_with_fixed_output(connection `$connection_default`)",
        "SELECT * FROM tvf_one_relation_one_model_arg_with_fixed_output(\n    \
         table keyvalue, model OneDoubleModel)",
    ] {
        let answer = answered(sql);
        assert!(
            !names_a_missing_model_or_connection(&answer),
            "every sample model and connection must resolve through analyzer lookup, \
             independently of the registration lists. Backticks make `$connection_default` \
             an ordinary identifier; `connection default` is a separate production. \
             Answer was: {answer}",
        );
    }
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

#[test]
fn erasing_column_ids_keeps_the_producer_and_the_name() {
    let first = "\
| +-KeyValue.Value#2 AS value [STRING]
| +-$query.b#3 AS b [INT64]
    +-column_list=[KeyValue.Value#2, $query.b#3]";
    let second = "\
| +-KeyValue.Value#5 AS value [STRING]
| +-$query.b#6 AS b [INT64]
    +-column_list=[KeyValue.Value#5, $query.b#6]";
    assert_eq!(erase_column_ids(first), erase_column_ids(second));
    assert_eq!(
        erase_column_ids("| +-$query.Key#3 AS Key [INT64]"),
        "| +-$query.Key# AS Key [INT64]",
    );
    assert_ne!(
        erase_column_ids("+-column_list=[KeyValue.Key#1]"),
        erase_column_ids("+-column_list=[$query.Key#3]"),
    );
    assert_ne!(
        erase_column_ids("| +-$col1#1 := Literal(type=INT64, value=1)"),
        erase_column_ids("| +-$col1#1 := Literal(type=INT64, value=2)"),
    );
}

#[cfg(test)]
fn a_syntax_error_case(sql: &str, recorded: &str) -> Case {
    Case {
        file: "synthetic.test".to_string(),
        sql: sql.to_string(),
        substitution: None,
        occurrence: 1,
        mode: Mode::Statement,
        config: crate::analyzer::corpus::Config::default(),
        expected: Some(Expected::error(recorded)),
        recorded_group: true,
    }
}

#[test]
fn only_missing_stored_value_table_views_are_outside_the_catalog_domain() {
    for name in ["AsStructView", "AsScalarView"] {
        let error = format!("ERROR: Table not found: {name} [at 1:15]");
        let missing = missing_catalog_object(&error).unwrap();
        assert_eq!(missing.reason, Reason::CatalogObjectCapabilityBigQueryLacks);
        assert!(missing.is_the_fixtures());
    }
    let missing =
        missing_catalog_object("ERROR: Table not found: TestStructWithUidValueTable [at 1:15]")
            .unwrap();
    assert_eq!(
        (missing.reason, missing.is_the_fixtures()),
        (Reason::CatalogGap, true),
        "a catalog value table still to build stays on the fixture's worklist rather than \
         leaving the denominator with the stored value-table views",
    );
    let catalog = crate::reference::catalog::sample_catalog();
    for name in ["TestStructValueTable", "Int64ValueTable"] {
        assert!(
            catalog
                .find_table(&[name])
                .is_ok_and(|table| table.is_value_table()),
            "{name}: a stored SQL table function gives BigQuery a catalog value table, so the \
             fixture supplies this one rather than declining it",
        );
    }
    for sql in [
        "WITH AsStructView AS (SELECT AS STRUCT 1 AS a, 2 AS b) SELECT * FROM AsStructView",
        "SELECT * FROM (SELECT AS VALUE '123') AS AsScalarView",
        "SELECT ab FROM OneStructView",
    ] {
        let mut case = a_syntax_error_case(sql, "ERROR: unused [at 1:1]");
        let tree = analyze_case(&case, &catalog).expect("a query-local value table must resolve");
        case.expected = Some(Expected::Tree(tree.trim_end_matches('\n').to_owned()));
        assert_eq!(evaluate(&case, &catalog, None).reason, None, "{sql}");
    }
}

#[cfg(test)]
fn a_parse_multiple_case(sql: &str) -> Case {
    let config = crate::analyzer::corpus::Config {
        parse_multiple: true,
        ..Default::default()
    };
    Case {
        file: "synthetic.test".to_string(),
        sql: sql.to_string(),
        substitution: None,
        occurrence: 1,
        mode: Mode::Statement,
        config,
        expected: None,
        recorded_group: true,
    }
}

#[test]
fn a_later_unsupported_answers_for_the_case_and_never_becomes_a_section() {
    let catalog = crate::reference::catalog::sample_catalog();

    let first_alone = analyze_multi(&a_parse_multiple_case("select 1;\n"), &catalog)
        .expect("`select 1` resolves");
    assert!(first_alone.starts_with("QueryStmt"), "{first_alone}");
    assert!(!first_alone.contains(corpus::SECTION_SEPARATOR));

    let case = a_parse_multiple_case("select 1;\nexecute immediate 'select 2';\n");
    match analyze_multi(&case, &catalog) {
        Err(Error::Unsupported { feature }) => {
            assert!(feature.contains("EXECUTE IMMEDIATE"), "{feature}");
        }
        other => panic!("a later Unsupported must answer for the case, got {other:?}"),
    }

    let case = a_parse_multiple_case("select 1;\nselect * from no_such_table;\n");
    let dump = analyze_multi(&case, &catalog).expect("the first statement resolved");
    let (tree, rejection) = dump
        .split_once(corpus::SECTION_SEPARATOR)
        .unwrap_or_else(|| panic!("two sections, got {dump}"));
    assert!(tree.starts_with("QueryStmt"), "{tree}");
    assert_eq!(rejection, "ERROR: Table not found: no_such_table [at 2:15]");
}

#[test]
fn an_override_replaces_the_recording_and_is_still_asserted() {
    let catalog = crate::reference::catalog::sample_catalog();
    let sql = "select 1 from KeyValue kv1 join KeyValue kv2 using (Key) on true";
    let case = a_syntax_error_case(
        sql,
        "ERROR: Syntax error: something upstream recorded [at 1:1]",
    );
    let ours = analyze_case(&case, &catalog)
        .expect_err("the input is a syntax error")
        .upstream_string();
    assert!(
        ours.starts_with(crate::analyzer::expectations::SYNTAX_ERROR_PREFIX),
        "{ours}"
    );

    assert!(evaluate(&case, &catalog, None).reason.is_some());
    assert_eq!(evaluate(&case, &catalog, Some(&ours)).reason, None);
    let other = "ERROR: Syntax error: Unexpected keyword ON [at 1:58]";
    assert!(evaluate(&case, &catalog, Some(other)).reason.is_some());
}

#[test]
#[should_panic(expected = "may only displace a recorded SYNTAX ERROR")]
fn an_override_cannot_displace_a_recorded_tree() {
    let catalog = crate::reference::catalog::sample_catalog();
    let mut case = a_syntax_error_case("select 1", "ERROR: Syntax error: x [at 1:1]");
    case.expected = Some(Expected::Tree("QueryStmt".to_string()));
    evaluate(&case, &catalog, Some("ERROR: Syntax error: x [at 1:1]"));
}

#[test]
fn an_unreproducible_option_excuses_a_difference_and_not_a_match() {
    let catalog = crate::reference::catalog::sample_catalog();
    let case_for = |recorded: &str, option: bool| {
        let mut case = a_syntax_error_case("select no_such_name", recorded);
        if option {
            case.config
                .unreproducible_options
                .insert("use_hints_allowlist");
        }
        case
    };
    let ours = analyze_case(&case_for("ERROR: x [at 1:1]", false), &catalog)
        .expect_err("the name does not resolve")
        .upstream_string();

    assert_eq!(
        evaluate(&case_for(&ours, false), &catalog, None).reason,
        None
    );
    assert_eq!(
        evaluate(&case_for(&ours, true), &catalog, None).reason,
        None
    );

    let other = "ERROR: Something else entirely [at 1:8]";
    assert_eq!(
        evaluate(&case_for(other, false), &catalog, None).reason,
        Some(Reason::WrongErrorMessage),
    );
    let excused = evaluate(&case_for(other, true), &catalog, None);
    assert_eq!(excused.reason, Some(Reason::UnmodelledContext));
    assert!(
        excused.actual.contains("use_hints_allowlist"),
        "{}",
        excused.actual
    );
}

#[test]
fn a_measured_plain_index_refusal_is_compared_before_duplicate_option_context() {
    let catalog = crate::reference::catalog::sample_catalog();
    let mut case = a_syntax_error_case(
        "create index i1 on KeyValue(Value) options (x=1, x=2);\n",
        "ERROR: Duplicate option specified for 'x' [at 1:50]",
    );
    case.config
        .unreproducible_options
        .insert("disallow_duplicate_options");
    let evaluation = evaluate(&case, &catalog, None);
    assert_eq!(evaluation.reason, Some(Reason::WrongError));
    assert_eq!(
        evaluation.actual,
        "ERROR: CREATE INDEX is not supported [at 1:1]",
    );
    let (reason, _) = crate::analyzer::comparison_reclassification(&case, &evaluation).unwrap();
    assert_eq!(reason, Reason::ConfigurationBigQueryLacks);
}

#[test]
fn the_plain_index_context_exception_requires_its_exact_refusal_and_only_duplicate_options() {
    use crate::analyzer::applicability::plain_index_refusal_precedes_duplicate_option_context;

    let catalog = crate::reference::catalog::sample_catalog();
    let case_for = |sql: &str| {
        let mut case =
            a_syntax_error_case(sql, "ERROR: Duplicate option specified for 'x' [at 1:50]");
        case.config
            .unreproducible_options
            .insert("disallow_duplicate_options");
        case
    };
    let sql = "create index i1 on KeyValue(Value) options (x=1, x=2);\n";
    let case = case_for(sql);
    let actual = "ERROR: CREATE INDEX is not supported [at 1:1]";
    for perturbed in [
        actual.replace("1:1", "1:2"),
        actual.replace("INDEX", "SEARCH INDEX"),
        actual.replace("ERROR: ", "Unsupported: "),
        actual.replace(" [at 1:1]", ""),
    ] {
        let mut evaluation = evaluate_against_recording(&case, &catalog, None);
        evaluation.actual = perturbed;
        assert!(!plain_index_refusal_precedes_duplicate_option_context(
            &case,
            &evaluation,
        ));
    }
    for options in [
        vec!["use_hints_allowlist"],
        vec!["disallow_duplicate_options", "use_hints_allowlist"],
    ] {
        let mut case = case_for(sql);
        case.config.unreproducible_options = options.into_iter().collect();
        assert_eq!(
            evaluate(&case, &catalog, None).reason,
            Some(Reason::UnmodelledContext),
        );
    }
    for sql in [
        "SELECT 1",
        "CREATE SEARCH INDEX i1 ON KeyValue(Value) OPTIONS(x=1, x=2)",
        "CREATE VECTOR INDEX i1 ON KeyValue(Value) OPTIONS(x=1, x=2)",
        "CREATE INDEX i ON",
    ] {
        let case = case_for(sql);
        let evaluation = evaluate(&case, &catalog, None);
        assert_eq!(
            evaluation.reason,
            Some(Reason::UnmodelledContext),
            "{sql}: {}",
            evaluation.actual,
        );
        assert!(!plain_index_refusal_precedes_duplicate_option_context(
            &case,
            &evaluation,
        ));
    }
    let mut other_context = case_for(sql);
    other_context
        .config
        .other_context
        .insert("unmodelled context");
    let evaluation = evaluate(&other_context, &catalog, None);
    assert_eq!(evaluation.reason, Some(Reason::UnmodelledContext));
    assert_eq!(evaluation.actual, "needs unmodelled context");
    let mut foreign_catalog = case_for(sql);
    foreign_catalog.config.use_database = "OtherCatalog".to_string();
    assert_eq!(
        evaluate(&foreign_catalog, &catalog, None).reason,
        Some(Reason::ForeignCatalog),
    );
    let mut preparation = case_for(sql);
    preparation.config.prepares_database = true;
    assert_eq!(
        evaluate(&preparation, &catalog, None).reason,
        Some(Reason::ForeignCatalog),
    );
}

#[test]
fn a_measured_like_fixture_refusal_is_compared_before_unused_column_pruning_context() {
    let catalog = crate::reference::catalog::sample_catalog();
    let mut case = a_syntax_error_case(
        "SELECT 'abc' LIKE ANY (FROM query_table |> DROP id, query_embedding, embedding, float_embedding)",
        "ERROR: Later subquery error [at 1:30]",
    );
    case.expected = Some(Expected::Tree("QueryStmt".to_string()));
    case.config
        .unreproducible_options
        .insert("prune_unused_columns");
    let evaluation = evaluate(&case, &catalog, None);
    assert_eq!(evaluation.reason, Some(Reason::NoTree));
    assert_eq!(
        evaluation.actual,
        "ERROR: The LIKE ANY|SOME|ALL operator does not support subquery expression as patterns. Patterns must be string or bytes; did you mean LIKE ANY (pattern1, pattern2, ...)? [at 1:24]"
    );
    let (reason, _) = crate::analyzer::comparison_reclassification(&case, &evaluation).unwrap();
    assert_eq!(reason, Reason::ConfigurationBigQueryLacks);
}

#[test]
fn the_like_fixture_context_exception_requires_only_pruning_and_the_measured_refusal() {
    use crate::analyzer::applicability::like_fixture_refusal_precedes_pruning_context;

    let catalog = crate::reference::catalog::sample_catalog();
    let case_for = |sql: &str| {
        let mut case = a_syntax_error_case(sql, "ERROR: Later subquery error [at 1:30]");
        case.expected = Some(Expected::Tree("QueryStmt".to_string()));
        case.config
            .unreproducible_options
            .insert("prune_unused_columns");
        case
    };
    let sql = "SELECT 'abc' LIKE ANY (FROM query_table |> DROP id, query_embedding, embedding, float_embedding)";
    let case = case_for(sql);
    let evaluation = evaluate_against_recording(&case, &catalog, None);
    assert!(like_fixture_refusal_precedes_pruning_context(
        &case,
        &evaluation
    ));
    for actual in [
        evaluation.actual.replace("1:24", "1:25"),
        evaluation.actual.replace(" [at 1:24]", ""),
        evaluation.actual.replace("mean LIKE ANY", "mean LIKE ALL"),
        evaluation.actual.replace("ERROR: ", "Unsupported: "),
    ] {
        let perturbed = Evaluation {
            actual,
            reason: evaluation.reason,
            expected: evaluation.expected.clone(),
        };
        assert!(!like_fixture_refusal_precedes_pruning_context(
            &case, &perturbed
        ));
    }
    for options in [
        vec!["use_hints_allowlist"],
        vec!["prune_unused_columns", "use_hints_allowlist"],
    ] {
        let mut case = case_for(sql);
        case.config.unreproducible_options = options.into_iter().collect();
        assert_eq!(
            evaluate(&case, &catalog, None).reason,
            Some(Reason::UnmodelledContext)
        );
    }
    for sql in [
        "SELECT 'abc' LIKE ANY('a%')",
        "SELECT 'abc' LIKE ANY(FROM MissingLikeTable20261024 |> EXTEND 'a%' AS pattern |> DROP key, TestEnum, AnotherTestEnum)",
        "SELECT missing, 'abc' LIKE ANY (FROM query_table |> DROP id, query_embedding, embedding, float_embedding)",
        "SELECT 'abc' LIKE ANY (FROM query_table |> DROP id, query_embedding, embedding, float_embedding) FROM UNNEST(missing)",
        "SELECT 'abc' LIKE ANY (FROM query_table |> DROP)",
    ] {
        let case = case_for(sql);
        let evaluation = evaluate(&case, &catalog, None);
        assert_eq!(
            evaluation.reason,
            Some(Reason::UnmodelledContext),
            "{sql}: {}",
            evaluation.actual
        );
        assert!(!like_fixture_refusal_precedes_pruning_context(
            &case,
            &evaluation
        ));
    }
    let mut other_context = case_for(sql);
    other_context
        .config
        .other_context
        .insert("unmodelled context");
    let evaluation = evaluate(&other_context, &catalog, None);
    assert_eq!(evaluation.reason, Some(Reason::UnmodelledContext));
    assert_eq!(evaluation.actual, "needs unmodelled context");
    let mut foreign_catalog = case_for(sql);
    foreign_catalog.config.use_database = "OtherCatalog".to_string();
    assert_eq!(
        evaluate(&foreign_catalog, &catalog, None).reason,
        Some(Reason::ForeignCatalog)
    );
    let mut preparation = case_for(sql);
    preparation.config.prepares_database = true;
    assert_eq!(
        evaluate(&preparation, &catalog, None).reason,
        Some(Reason::ForeignCatalog)
    );
}

#[test]
fn an_unreproducible_option_does_not_absorb_the_porting_frontier() {
    let catalog = crate::reference::catalog::sample_catalog();
    let mut case = a_syntax_error_case("EXECUTE IMMEDIATE 'select 1'", "ERROR: x [at 1:1]");
    case.config
        .unreproducible_options
        .insert("parse_location_record_type");
    assert_eq!(
        evaluate(&case, &catalog, None).reason,
        Some(Reason::UnsupportedButRejected),
        "an unimplemented EXECUTE IMMEDIATE resolver remains a porting gap despite unrelated \
         options",
    );
}

#[test]
fn a_bounded_option_excuses_only_the_differences_it_can_make() {
    let listed: Vec<(&str, &[Reason])> = BOUNDED_OPTIONS.to_vec();
    assert_eq!(
        listed,
        [
            ("debug_string_linear_mode", TREE_DIFFERENCES),
            ("debug_string_use_box_glyphs", TREE_DIFFERENCES),
            (
                "parse_location_record_type",
                &[
                    Reason::WrongTree,
                    Reason::SharedColumnIdSequence,
                    Reason::WrongErrorPosition,
                ][..],
            ),
        ],
    );
    assert_eq!(
        TREE_DIFFERENCES,
        [Reason::WrongTree, Reason::SharedColumnIdSequence]
    );

    let catalog = crate::reference::catalog::sample_catalog();
    let case_for = |sql: &str, recorded: Expected, options: &[&'static str]| {
        let mut case = a_syntax_error_case(sql, "ERROR: unused [at 1:1]");
        case.expected = Some(recorded);
        case.config.unreproducible_options = options.iter().copied().collect();
        case
    };
    let resolved = analyze_case(
        &case_for("select 1 as x", Expected::Tree(String::new()), &[]),
        &catalog,
    )
    .expect("a literal resolves");
    assert!(resolved.contains("#1"), "{resolved}");
    let renumbered = resolved.trim_end_matches('\n').replace("#1", "#7");
    let tree = || Expected::Tree("QueryStmt\n+-parse_location=0-13".to_string());
    let message = || Expected::error("ERROR: Something else entirely [at 1:8]");
    let position = || Expected::error("ERROR: Unrecognized name: no_such_name [at 1:9]");
    for (option, excused) in [
        ("debug_string_linear_mode", false),
        ("debug_string_use_box_glyphs", false),
        ("parse_location_record_type", true),
    ] {
        let excused_position = if excused {
            Reason::UnmodelledContext
        } else {
            Reason::WrongErrorPosition
        };
        for (sql, recorded, reason) in [
            ("select no_such_name", message(), Reason::WrongErrorMessage),
            ("select no_such_name", position(), excused_position),
            ("select no_such_name", tree(), Reason::NoTree),
            ("select 1 as x", message(), Reason::NoError),
            ("select 1 as x", tree(), Reason::UnmodelledContext),
        ] {
            let evaluation = evaluate(&case_for(sql, recorded, &[option]), &catalog, None);
            assert_eq!(evaluation.reason, Some(reason), "{option}: {sql}");
        }
        let mut shared = case_for(
            "select 1 as x",
            Expected::Tree(renumbered.clone()),
            &[option],
        );
        shared.config.shared_column_id_sequence = true;
        let evaluation = evaluate(&shared, &catalog, None);
        assert_eq!(
            evaluation.reason,
            Some(Reason::UnmodelledContext),
            "{option}"
        );
        shared.config.unreproducible_options.clear();
        assert_eq!(
            evaluate(&shared, &catalog, None).reason,
            Some(Reason::SharedColumnIdSequence),
        );
        let other = evaluate(
            &case_for(
                "select no_such_name",
                message(),
                &[option, "use_hints_allowlist"],
            ),
            &catalog,
            None,
        );
        assert_eq!(other.reason, Some(Reason::UnmodelledContext));
        assert!(
            other.actual.contains("[use_hints_allowlist]"),
            "{}",
            other.actual
        );
    }
    let analysis_option = evaluate(
        &case_for(
            "select no_such_name",
            message(),
            &["use_constant_evaluator"],
        ),
        &catalog,
        None,
    );
    assert_eq!(analysis_option.reason, Some(Reason::UnmodelledContext));
    assert!(
        analysis_option.actual.contains("[use_constant_evaluator]"),
        "{}",
        analysis_option.actual
    );
}

#[test]
fn a_failed_table_lookup_asks_the_fixture_and_not_the_message() {
    let catalog = crate::reference::catalog::sample_catalog();
    let case_for = |sql: &str, recorded: &str| {
        let mut case = a_syntax_error_case(sql, recorded);
        case.file = "nested_catalog.test".to_string();
        case
    };

    let case = case_for(
        "select 1 from TableWithGeneratedColumn",
        "ERROR: whatever [at 1:1]",
    );
    assert_eq!(
        evaluate(&case, &catalog, None).reason,
        Some(Reason::CatalogGap),
    );

    let case = case_for(
        "select 1 from KeyValue kv, kv",
        "ERROR: something upstream said [at 1:1]",
    );
    assert_eq!(
        evaluate(&case, &catalog, None).reason,
        Some(Reason::NotATableName),
    );

    let ours = analyze_case(&case, &catalog)
        .expect_err("kv is not a table")
        .upstream_string();
    assert!(ours.starts_with("ERROR: Table not found: kv"), "{ours}");
    assert_eq!(
        evaluate(&case_for(&case.sql, &ours), &catalog, None).reason,
        None
    );
}

#[test]
fn the_pseudo_column_rule_reads_the_directive_and_only_the_directive() {
    let case_in = |mode: ddl_pseudo_columns::Mode, expected: Expected| Case {
        file: "create_table.test".to_string(),
        sql: "select 1".to_string(),
        substitution: None,
        occurrence: 1,
        mode: Mode::Statement,
        config: crate::analyzer::corpus::Config {
            ddl_pseudo_column_mode: mode,
            ..crate::analyzer::corpus::Config::default()
        },
        expected: Some(expected),
        recorded_group: true,
    };
    let catalog = crate::reference::catalog::sample_catalog();
    let reason_for = |mode, expected| evaluate(&case_in(mode, expected), &catalog, None).reason;

    let recorded = || Expected::Tree("CreateTableStmt\n+-pseudo_column_list=t.[a#5]".to_string());
    assert_eq!(
        reason_for(ddl_pseudo_columns::Mode::Callback, recorded()),
        Some(Reason::DdlPseudoColumns),
    );
    for mode in [
        ddl_pseudo_columns::Mode::List,
        ddl_pseudo_columns::Mode::None,
    ] {
        assert_eq!(reason_for(mode, recorded()), Some(Reason::WrongTree));
    }
    assert_eq!(
        reason_for(
            ddl_pseudo_columns::Mode::Callback,
            Expected::Error {
                line: "ERROR: Unrecognized name: x [at 1:1]".to_string(),
                message: "ERROR: Unrecognized name: x".to_string(),
                position: Some("1:1".to_string()),
            },
        ),
        Some(Reason::DdlPseudoColumns),
    );
}

#[test]
fn a_measured_graph_ddl_refusal_is_compared_before_the_sample_annotation_context() {
    let catalog = crate::reference::catalog::sample_catalog();
    let case_for = |sql: &str, options: &[&'static str]| {
        let mut case = a_syntax_error_case(sql, "ERROR: unused [at 1:1]");
        case.expected = Some(Expected::Tree(
            "CreatePropertyGraphStmt\n+-name_path=g".to_string(),
        ));
        case.config.unreproducible_options = options.iter().copied().collect();
        case
    };
    let dynamic =
        "CREATE PROPERTY GRAPH g NODE TABLES (DynamicGraphNode DYNAMIC LABEL (nodeLabelCol))";
    let inlined = "CREATE PROPERTY GRAPH g NODE TABLES (Person EDGE AS owns JOIN KEY (id) REFERENCES \
                   Account (id), Account KEY (id))";
    for sql in [dynamic, inlined] {
        let case = case_for(sql, &["enable_sample_annotation"]);
        let evaluation = evaluate(&case, &catalog, None);
        assert_eq!(evaluation.reason, Some(Reason::NoTree), "{sql}");
        let (reason, _) =
            crate::analyzer::comparison_reclassification(&case, &evaluation).expect(sql);
        assert_eq!(reason, Reason::ConfigurationBigQueryLacks, "{sql}");
    }
    let recorded_as = |line: &str| {
        let mut case = case_for(dynamic, &["enable_sample_annotation"]);
        case.expected = Some(Expected::error(line));
        case
    };
    let at_ours =
        recorded_as("ERROR: DYNAMIC LABEL clause must hold direct column reference [at 1:70]");
    let evaluation = evaluate(&at_ours, &catalog, None);
    assert_eq!(
        evaluation.actual,
        "ERROR: Dynamic label is not supported [at 1:70]"
    );
    let (reason, _) = crate::analyzer::comparison_reclassification(&at_ours, &evaluation).unwrap();
    assert_eq!(reason, Reason::ConfigurationBigQueryLacks);
    assert_eq!(
        evaluate(
            &recorded_as("ERROR: Unrecognized name: missing [at 1:8]"),
            &catalog,
            None
        )
        .reason,
        Some(Reason::UnmodelledContext),
        "a recorded error ahead of our refusal is no evidence for it",
    );
    for (sql, options) in [
        (
            dynamic,
            &["enable_sample_annotation", "use_hints_allowlist"][..],
        ),
        (dynamic, &["prune_unused_columns"][..]),
        (
            "CREATE PROPERTY GRAPH g NODE TABLES (Person)",
            &["enable_sample_annotation"][..],
        ),
    ] {
        assert_eq!(
            evaluate(&case_for(sql, options), &catalog, None).reason,
            Some(Reason::UnmodelledContext),
            "{sql} under {options:?}",
        );
    }
}

#[test]
fn a_feature_gate_refusal_is_compared_before_unused_column_pruning_context() {
    use crate::feature::LanguageFeature;

    let catalog = crate::reference::catalog::sample_catalog();
    let case_for = |features: &[LanguageFeature], options: &[&'static str]| {
        let mut case = a_syntax_error_case("GRAPH aml\nINSERT (n:Person {id: 1})", "ERROR: unused");
        case.expected = Some(Expected::Tree("GeneralizedQueryStmt".to_string()));
        case.config.features = features.iter().copied().collect();
        case.config.unreproducible_options = options.iter().copied().collect();
        case
    };
    let graph = [
        LanguageFeature::SqlGraph,
        LanguageFeature::SqlGraphAdvancedQuery,
        LanguageFeature::SqlGraphReturnExtensions,
    ];
    let with_insert = [&graph[..], &[LanguageFeature::SqlGraphTerminalInsert]].concat();
    let case = case_for(&with_insert, &["prune_unused_columns"]);
    let evaluation = evaluate(&case, &catalog, None);
    assert_eq!(evaluation.reason, Some(Reason::NoTree));
    assert_eq!(
        evaluation.actual,
        "ERROR: Graph INSERT is not supported [at 2:1]"
    );
    let (reason, _) = crate::analyzer::comparison_reclassification(&case, &evaluation).unwrap();
    assert_eq!(reason, Reason::FeatureOnBigQueryLacksIt);
    for (features, options) in [
        (&graph[..], &["prune_unused_columns"][..]),
        (
            &with_insert[..],
            &["prune_unused_columns", "use_hints_allowlist"][..],
        ),
        (&with_insert[..], &["enable_sample_annotation"][..]),
    ] {
        assert_eq!(
            evaluate(&case_for(features, options), &catalog, None).reason,
            Some(Reason::UnmodelledContext),
            "{features:?} under {options:?}",
        );
    }
}
