use crate::analyzer::corpus::{self, Case, Expected, Mode, ParameterMode};
use crate::analyzer::expectations::{SYNTAX_ERROR_PREFIX, recording_allows_syntax_evidence};
use crate::analyzer::{overrides, pacific_time};
use crate::harness::outcome::{Evaluation, Kind, Reason};
use crate::harness::word::uses_word;
use crate::reference::catalog::{self, MissingObject, missing_object};
use crate::reference::dump::{upstream_debug_string, upstream_expression_debug_string};
use bigquerysql as fe;
use bigquerysql::types::{
    Collation, StructField, TypeParameterTree, TypeParameters, struct_type_name,
};
use bigquerysql::{
    AnalyzeOptions, AnalyzedType, Catalog, Error, ErrorKind, QueryParameters, TemporaryTableHolder,
    Type,
};
use fe::dialect::{DeprecationWarningExt as _, ErrorExt as _};

fn options_for(case: &Case) -> AnalyzeOptions {
    let config = &case.config;
    let is_supported = |ty: &Type| match ty {
        Type::Numeric => config.features.contains("NUMERIC_TYPE"),
        Type::BigNumeric => config.features.contains("BIGNUMERIC_TYPE"),
        Type::Json => config.features.contains("JSON_TYPE"),
        Type::Float32 => !config.features.contains("DISABLE_FLOAT32"),
        _ => true,
    };
    let named = || {
        catalog::parameters().filter(|(_, ty)| match ty {
            Type::Array(element) => is_supported(element),
            ty => is_supported(ty),
        })
    };
    let positional = || config.positional_parameter_types.iter().cloned();
    let parameters = match (config.parameter_mode, config.allow_undeclared_parameters) {
        (ParameterMode::Named, false) => QueryParameters::named(named()),
        (ParameterMode::Named, true) => QueryParameters::undeclared_named(named()),
        (ParameterMode::Positional, false) => QueryParameters::positional(positional()),
        (ParameterMode::Positional, true) => QueryParameters::UndeclaredPositional,
        (ParameterMode::None, _) => QueryParameters::None,
    };
    AnalyzeOptions::default()
        .with_default_time_zone(pacific_time::default_time_zone())
        .with_time_zone_offsets(std::sync::Arc::new(pacific_time::PacificTime))
        .with_temporary_table_holder(TemporaryTableHolder::ScriptOrSession)
        .with_query_parameters(parameters)
}

pub fn analyze_case(case: &Case, catalog: &dyn Catalog) -> Result<String, Error> {
    match case.config.mode {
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
            let ty = fe::parse_type(&case.sql)?;
            let AnalyzedType {
                ty,
                type_parameters,
                collation,
            } = fe::analyze_type(&ty, &case.sql, catalog)?;
            Ok(type_name(&ty, &type_parameters, &collation))
        }
        Mode::MeasureExpression => Err(Error::unsupported(
            "mode=measure_expression (no analyzer entry point for a measure expression)",
        )),
    }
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

/// A type with its parameters and collations.
fn type_name(ty: &Type, parameters: &TypeParameterTree, collation: &Collation) -> String {
    let child = |ty: &Type, index| type_name(ty, parameters.child(index), &collation.child(index));
    let mut name = match ty {
        Type::Array(element) => format!("ARRAY<{}>", child(element, 0)),
        Type::Range(element) => format!("RANGE<{}>", child(element, 0)),
        Type::Struct(fields) => {
            let field = |(index, field): (usize, &StructField)| child(&field.ty, index);
            let names = fields.iter().map(|field| field.name.as_deref());
            struct_type_name(names.zip(fields.iter().enumerate().map(field)))
        }
        ty => ty.internal_type_name(),
    };
    match parameters.parameters {
        TypeParameters::Unspecified => {}
        TypeParameters::StringLength(length) => name += &format!("({length})"),
        TypeParameters::MaxStringLength => name += "(MAX)",
        TypeParameters::NumericDigits { precision, scale } => {
            name += &format!("({precision}, {scale})");
        }
        TypeParameters::MaxNumericDigits { scale } => name += &format!("(MAX, {scale})"),
    }
    if let Some(collation) = collation.scalar_name() {
        name += &format!(" COLLATE '{collation}'");
    }
    name
}

pub fn resolve_case(
    case: &Case,
    catalog: &dyn Catalog,
) -> Option<bigquerysql::resolved::Statement> {
    match case.config.mode {
        Mode::Statement => fe::analyze_with(&case.sql, catalog, &options_for(case))
            .ok()
            .map(bigquerysql::Analysis::into_statement),
        Mode::Expression | Mode::Type | Mode::MeasureExpression => None,
    }
}

pub const RESOLVED_SUCCESSFULLY: &str = "(resolved successfully)";

/// Compares our answer for `case` with its recording, or with the syntax error `bigquery_error`
/// that BigQuery reports instead, and says why BigQuery answers as we do where they differ.
pub fn evaluate(case: &Case, catalog: &dyn Catalog, bigquery_error: Option<&str>) -> Evaluation {
    let mut evaluation = evaluate_against_recording(case, catalog, bigquery_error);
    if evaluation.kind() == Some(Kind::Inapplicable) {
        return evaluation;
    }
    let missing_table = match bigquery_error {
        None => missing_table(case),
        Some(_) => None,
    };
    let found = missing_table.or_else(|| {
        evaluation.reason.filter(|reason| reason.is_comparison())?;
        let options = options_explaining(case, &evaluation);
        let Evaluation {
            actual, expected, ..
        } = &evaluation;
        overrides::find(case, actual, expected, &options).or_else(|| {
            let option = options.first()?;
            let why = "a setting this crate has no counterpart for";
            let actual = format!("{actual}\n\n(recorded under [{option}], {why})");
            Some((Reason::UnmodelledContext, actual))
        })
    });
    if let Some((reason, actual)) = found {
        evaluation.reason = Some(reason);
        evaluation.actual = actual;
    } else if evaluation.reason.is_none() && bigquery_error.is_some() {
        evaluation.reason = Some(Reason::BigQuerySyntaxError);
    }
    if matches!(evaluation.kind(), Some(Kind::Library | Kind::Harness))
        && names_a_type_bigquery_lacks(case)
    {
        evaluation.reason = Some(Reason::TypeBigQueryLacks);
        evaluation.actual.clear();
    }
    evaluation
}

/// Whether the statement or the recording has a `UUID` or a type of a `.proto` file. The tests write
/// the names of the latter with the package `googlesql_test`, and a tree writes a message as
/// `PROTO<name>`.
fn names_a_type_bigquery_lacks(case: &Case) -> bool {
    let recorded = case.expected.as_ref().map_or("", Expected::text);
    [&case.sql, recorded].iter().any(|text| {
        text.contains("googlesql_test.") || text.contains("PROTO<") || uses_word(text, "UUID")
    })
}

/// The first table of `case` that BigQuery cannot have, where BigQuery looks the tables up before it
/// analyzes the statement: it answers `Not found: Table ...` then, whatever the recording is. On
/// bigquerytest-503519 (2026-11-08) a missing table comes before the SELECT WITH mode error, which
/// comes before a missing table-valued function; smallquery's spectest
/// query/missing-tables-before-analysis.yml pins both. A missing table in a TABLE argument (also of
/// HOP, TUMBLE or a missing function), a TABLE statement, a hint, a SELECT WITH OPTIONS subquery, a
/// FOR SYSTEM_TIME read, a LIKE ANY subquery or a braced constructor comes first too.
fn missing_table(case: &Case) -> Option<(Reason, String)> {
    if case.config.mode != Mode::Statement || case.config.parse_multiple {
        return None;
    }
    let statement = fe::parse(&case.sql).ok()?;
    let tables = fe::service::prefetch::tables_looked_up_before_analysis(&statement);
    tables.into_iter().find_map(|path| {
        let [name] = &path.names[..] else {
            return None;
        };
        let missing = missing_object("table", name.as_str())?;
        Some((missing.reason?, format!("table {}", missing.name)))
    })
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
    bigquery_error: Option<&str>,
) -> Evaluation {
    let overridden = bigquery_error.map(|error| {
        assert!(
            matches!(&case.expected, Some(Expected::Error(recorded))
                if recording_allows_syntax_evidence(recorded)),
            "a measured error may only displace a recorded SYNTAX ERROR, unlike that of {}",
            case.key(),
        );
        assert!(
            error.starts_with(SYNTAX_ERROR_PREFIX),
            "{error:?} is no syntax error"
        );
        Expected::Error(error.to_owned())
    });
    let expected = overridden.as_ref().or(case.expected.as_ref());
    let config = &case.config;
    let skipped = |reason, actual| Evaluation {
        reason: Some(reason),
        expected: expected.map_or("", Expected::text).to_owned(),
        actual,
    };
    let Some(recorded) = expected else {
        return skipped(Reason::NoExpectedOutput, String::new());
    };
    if config.use_database != "SampleCatalog" || config.prepares_database {
        let database = &config.use_database;
        return skipped(Reason::ForeignCatalog, format!("use_database={database}"));
    }
    if let Some(what) = config.other_context.first() {
        return skipped(Reason::UnmodelledContext, format!("needs {what}"));
    }
    if config.ddl_pseudo_column_callback {
        let why = "recorded under ddl_pseudo_column_mode=callback (run_analyzer_test.cc:808-829); \
                   the front end declares BigQuery's two and takes no callback";
        return skipped(Reason::DdlPseudoColumns, why.to_owned());
    }

    let resolved = (Reason::NoError, RESOLVED_SUCCESSFULLY);
    let mut evaluation = Evaluation::new(analyze_case(case, catalog), recorded, resolved);
    let ours = &evaluation.actual;
    if evaluation.reason == Some(Reason::WrongTree)
        && config.shared_column_id_sequence
        && erase_column_ids(recorded.text()) == erase_column_ids(ours)
    {
        evaluation.reason = Some(Reason::SharedColumnIdSequence);
    } else if evaluation.reason.is_some()
        && let Some(missing) = name_not_found(ours)
    {
        if missing.is_listed() && missing.is_found_in(recorded, &case.sql) {
            evaluation.reason = Some(missing.reason);
            evaluation.actual = missing.label();
        } else if missing.reason == Reason::CatalogGap {
            evaluation.reason = Some(Reason::NotATableName);
        }
    }
    evaluation
}

/// A name that an error reports as not found.
#[derive(Debug)]
pub struct NameNotFound<'a> {
    pub reason: Reason,
    kind: &'static str,
    name: &'a str,
    listed: Option<&'static MissingObject>,
}

impl NameNotFound<'_> {
    pub fn is_listed(&self) -> bool {
        self.listed.is_some()
    }

    /// Whether `recorded` shows that GoogleSQL found the object. Only an unrecognized name needs
    /// that, which can also be a column. A tree must have the constant. For an error, the
    /// statement must have the name once, unqualified, and the error must not report it.
    fn is_found_in(&self, recorded: &Expected, sql: &str) -> bool {
        let Some(MissingObject { name, .. }) = self.listed.filter(|_| self.kind == "name") else {
            return true;
        };
        match recorded {
            Expected::Tree(tree) => [',', '.']
                .iter()
                .any(|end| tree.contains(&format!("Constant({name}{end}"))),
            Expected::Error(line) => {
                unqualified_uses(sql, name) == 1
                    && name_not_found(line).is_none_or(|theirs| {
                        theirs.listed.is_none_or(|listed| listed.name != *name)
                    })
            }
        }
    }

    /// The kind and name of the object.
    pub fn label(&self) -> String {
        let name = self.listed.map_or(self.name, |listed| listed.name);
        format!("{} {name}", self.kind)
    }
}

/// How each error about a missing object starts, with the kind of the object and the reason of
/// the cases that fail with it. An unrecognized name can also be a column, so it has a reason only
/// if BigQuery cannot have a constant of that name.
const NOT_FOUND: [(&str, &str, Option<Reason>); 8] = [
    ("Table not found: ", "table", Some(Reason::CatalogGap)),
    (
        "Not found: Property graph ",
        "property graph",
        Some(Reason::PropertyGraphGap),
    ),
    (
        "Table-valued function not found: ",
        "table-valued function",
        Some(Reason::TableValuedFunctionGap),
    ),
    (
        "Function not found: ",
        "function",
        Some(Reason::FunctionGap),
    ),
    ("Type not found: ", "type", Some(Reason::TypeGap)),
    ("Model not found: ", "model", Some(Reason::ModelGap)),
    (
        "Connection not found: ",
        "connection",
        Some(Reason::ConnectionGap),
    ),
    ("Unrecognized name: ", "name", None),
];

pub fn name_not_found(error: &str) -> Option<NameNotFound<'_>> {
    let error = error.strip_prefix("ERROR: ")?;
    let (rest, kind, reason) = NOT_FOUND
        .iter()
        .find_map(|&(start, kind, reason)| Some((error.strip_prefix(start)?, kind, reason)))?;
    let before = |text: &'_ str, end| text.find(end).unwrap_or(text.len());
    let name = &rest[..before(rest, " [at ")];
    let name = &name[..before(name, "; Did you mean ")];
    let listed = missing_object(kind, &name.replace('`', ""));
    let reason = listed.and_then(|object| object.reason).or(reason)?;
    (!name.is_empty()).then_some(NameNotFound {
        reason,
        kind,
        name,
        listed,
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

/// `tree` without the number of every column, as in `Key#13`.
fn erase_column_ids(tree: &str) -> String {
    let mut parts = tree.split('#');
    let mut out = parts.next().unwrap_or_default().to_owned();
    for part in parts {
        out.push('#');
        out.push_str(part.trim_start_matches(|c: char| c.is_ascii_digit()));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::analyzer::testdata_dir;
    use crate::reference::catalog::sample_catalog;

    fn case(sql: &str, recorded: &str) -> Case {
        let recorded = if recorded.starts_with("ERROR: ") {
            Expected::Error(recorded.to_owned())
        } else {
            Expected::Tree(recorded.to_owned())
        };
        Case::synthetic("synthetic.test", sql, Some(recorded))
    }

    fn answer(mode: Mode, sql: &str, catalog: &dyn Catalog) -> String {
        let mut case = case(sql, "ERROR: unread [at 1:1]");
        case.config.mode = mode;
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
            ("float64", "DOUBLE"),
            (
                "array<struct<`select` float64>>",
                "ARRAY<STRUCT<`select` DOUBLE>>",
            ),
        ] {
            assert_eq!(
                answer(Mode::Type, sql, &sample_catalog()),
                expected,
                "{sql}"
            );
        }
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
    fn a_failing_case_with_a_type_bigquery_lacks_is_ignored() {
        for (sql, recorded, reason) in [
            (
                "SELECT NEW googlesql_test.TestExtraPB {a: 1}",
                "ERROR: Another [at 1:8]",
                Some(Reason::TypeBigQueryLacks),
            ),
            (
                "SELECT 1",
                "| +-a#1 [PROTO<googlesql.AnonOutputWithReport>]",
                Some(Reason::TypeBigQueryLacks),
            ),
            (
                "SELECT CAST('x' AS uuid)",
                "ERROR: Another [at 1:8]",
                Some(Reason::TypeBigQueryLacks),
            ),
            (
                "SELECT NEW googlesql_test.TestExtraPB {a: 1}",
                "ERROR: Braced constructors are not supported [at 1:8]",
                None,
            ),
            (
                "SELECT GENERATE_UUID(1)",
                "ERROR: Another [at 1:8]",
                Some(Reason::WrongErrorMessage),
            ),
            (
                "SELECT {a: 1}",
                "ERROR: Another [at 1:8]",
                Some(Reason::WrongErrorMessage),
            ),
        ] {
            let evaluation = evaluate(&case(sql, recorded), &sample_catalog(), None);
            assert_eq!(evaluation.reason, reason, "{sql}");
        }
    }

    #[test]
    fn a_not_found_error_names_the_object_and_says_whether_the_fixture_lists_it() {
        let table = "
            property graph aml_dml | PropertyGraphGap listed | Not found: Property graph aml_dml
            property graph aml_dynamic | CatalogObjectCapabilityBigQueryLacks listed | Not found: Property graph aml_dynamic
            property graph amt | PropertyGraphGap | Not found: Property graph amt
            table NoSuchTable | CatalogGap | Table not found: NoSuchTable; Did you mean SuchTable? [at 1:7]
            table KeyValue | CatalogGap | Table not found: KeyValue [at 2:6]
            table KeyValueFindOnly | CatalogObjectCapabilityBigQueryLacks listed | Table not found: KeyValueFindOnly [at 2:6]
            table AsStructView | CatalogObjectCapabilityBigQueryLacks listed | Table not found: AsStructView [at 1:15]
            table AsScalarView | CatalogObjectCapabilityBigQueryLacks listed | Table not found: AsScalarView [at 1:15]
            table TestStructWithUidValueTable | CatalogGap listed | Table not found: TestStructWithUidValueTable [at 1:15]
            table-valued function vector_search | TableValuedFunctionGap | Table-valued function not found: vector_search [at 1:15]
            table-valued function tvf_relation_arg_scalar_arg_named_lambda | CatalogObjectCapabilityBigQueryLacks listed | Table-valued function not found: tvf_relation_arg_scalar_arg_named_lambda [at 2:9]
            function fn_array_filter | FunctionGap listed | Function not found: fn_array_filter [at 1:8]
            function nested_catalog.fn_for_argument_alias | CatalogObjectCapabilityBigQueryLacks listed | Function not found: nested_catalog.fn_for_argument_alias [at 1:8]
            function MAP_GET | FunctionGap | Function not found: MAP_GET [at 1:8]
            type googlesql.functions.RoundingMode | CatalogObjectTypeBigQueryLacks listed | Type not found: googlesql.functions.RoundingMode [at 1:21]
            type googlesql.functions.RoundingMode | CatalogObjectTypeBigQueryLacks listed | Type not found: `googlesql.functions.RoundingMode` [at 1:21]
            type DeclInt | TypeGap listed | Type not found: DeclInt [at 1:21]
            type int32 | TypeGap | Type not found: int32 [at 1:18]
            type VECTOR | TypeGap | Type not found: VECTOR [at 1:18]
            model randommodel | ModelGap | Model not found: randommodel [at 2:27]
            connection nested_catalog.connection2 | ConnectionGap | Connection not found: nested_catalog.connection2 [at 2:16]
            name JSON_ENUM | CatalogObjectTypeBigQueryLacks listed | Unrecognized name: JSON_ENUM [at 1:62]
            name nested_catalog | CatalogObjectCapabilityBigQueryLacks listed | Unrecognized name: nested_catalog [at 1:8]
        ";
        for row in table.trim().lines().map(str::trim) {
            let error = format!("ERROR: {}", row.rsplit(" | ").next().unwrap_or_default());
            let missing = name_not_found(&error).expect("a name is missing");
            let listed = if missing.is_listed() { " listed" } else { "" };
            let (name, reason) = (missing.label(), missing.reason);
            assert_eq!(
                format!("{name} | {reason:?}{listed} | {}", &error[7..]),
                row
            );
        }
        // Columns are unrecognized names too, and BigQuery has INT64 constants.
        for name in ["TestConstantInt64", "Key"] {
            let error = format!("ERROR: Unrecognized name: {name} [at 1:8]");
            assert!(name_not_found(&error).is_none(), "{name}");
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
            let missing = name_not_found(ours).expect("a name is missing");
            let recorded = case(sql, recorded).expected.expect("a recording");
            assert_eq!(missing.is_found_in(&recorded, sql), resolved, "{sql}");
        }
    }

    #[test]
    fn a_table_bigquery_cannot_have_is_missing_where_tables_are_looked_up_first() {
        let recorded = |sql| case(sql, "QueryStmt");
        for (sql, table) in [
            (
                "select with anonymization anon_count(*) from ProtoAnonymizationUid",
                "table ProtoAnonymizationUid",
            ),
            (
                "SELECT 1 FROM KeyValue, (SELECT 1 FROM testwithprotouidvaluetable)",
                "table TestWithProtoUidValueTable",
            ),
            (
                "CREATE TABLE t AS SELECT * FROM KeyValueLazy",
                "table KeyValueLazy",
            ),
            (
                "CREATE VIEW v AS SELECT 1 FROM KeyValue JOIN ProtoAnonymizationUid ON TRUE",
                "table ProtoAnonymizationUid",
            ),
            (
                "SELECT * FROM tvf_one_relation_arg_with_fixed_output(TABLE EnumTable)",
                "table EnumTable",
            ),
            ("SELECT @{ key1=1 } 1 FROM TestTable", "table TestTable"),
        ] {
            let reason = if table == "table KeyValueLazy" {
                Reason::CatalogObjectCapabilityBigQueryLacks
            } else {
                Reason::CatalogObjectTypeBigQueryLacks
            };
            assert_eq!(
                missing_table(&recorded(sql)),
                Some((reason, table.to_owned()))
            );
        }
        for sql in [
            "select with anonymization anon_count(*) from KeyValue",
            "select 1 from TestStructWithUidValueTable",
            "WITH ProtoAnonymizationUid AS (SELECT 1 AS x) SELECT x FROM ProtoAnonymizationUid",
            "select 1 from no_such_catalog_table",
            "select 1 from nested_catalog.ProtoAnonymizationUid",
            "INSERT INTO KeyValue SELECT * FROM ProtoAnonymizationUid",
        ] {
            assert_eq!(missing_table(&recorded(sql)), None, "{sql}");
        }
        let mut expression = recorded("select 1 from ProtoAnonymizationUid");
        expression.config.mode = Mode::Expression;
        assert_eq!(missing_table(&expression), None);
    }

    #[test]
    fn every_missing_object_is_in_the_corpus() {
        let cases = corpus::read(&testdata_dir());
        let sql: Vec<_> = cases.iter().map(|case| case.sql.replace('`', "")).collect();
        let unused: Vec<_> = crate::reference::catalog::MISSING
            .iter()
            .map(|object| object.name)
            .filter(|name| !sql.iter().any(|sql| uses_word(sql, name)))
            .collect();
        assert_eq!(unused, [""; 0]);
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
        let wrong = Some(Reason::WrongError);
        assert_eq!(evaluate(&case, &catalog, None).reason, wrong);
        assert_eq!(
            evaluate(&case, &catalog, Some(&ours)).reason,
            Some(Reason::BigQuerySyntaxError)
        );
        let other = "ERROR: Syntax error: Unexpected keyword ON [at 1:58]";
        let wrong = Some(Reason::WrongErrorMessage);
        assert_eq!(evaluate(&case, &catalog, Some(other)).reason, wrong);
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
                Some(Reason::UnsupportedInvalidSql),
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
