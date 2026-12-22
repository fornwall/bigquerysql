use crate::analyzer::corpus::{self, Case, Expected, Mode, ParameterMode};
use crate::analyzer::expectations::{SYNTAX_ERROR_PREFIX, recording_allows_syntax_evidence};
use crate::analyzer::{overrides, pacific_time};
use crate::harness::outcome::{Evaluation, Kind, Reason};
use crate::harness::word::uses_word;
use crate::reference::catalog::{self, MissingObject, missing_object};
use crate::reference::dump::{
    upstream_debug_string, upstream_error, upstream_expression_debug_string, upstream_warning,
};
use bigquerysql as fe;
use bigquerysql::ast::{CreateScope, StatementKind, visit::Node};
use bigquerysql::types::{
    Collation, StructField, TypeParameterTree, TypeParameters, struct_type_name,
};
use bigquerysql::{
    AnalyzeOptions, AnalyzedType, Catalog, Error, ErrorKind, QueryParameters, TemporaryTableHolder,
    Type,
};

fn options_for(case: &Case) -> AnalyzeOptions {
    let config = &case.config;
    let is_supported = |ty: &Type| match ty {
        Type::Numeric => config.features.contains("NUMERIC_TYPE"),
        Type::BigNumeric => config.features.contains("BIGNUMERIC_TYPE"),
        Type::Json => config.features.contains("JSON_TYPE"),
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
            } = fe::analyze_type(&ty, &case.sql)?;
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
                rendered.push(upstream_error(&e));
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
        tree.push_str(&upstream_warning(warning, sql));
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

/// Whether `tree` has a cast that `catalog::with_bigquery_types` left without a purpose.
fn casts_a_type_to_itself(tree: &str) -> bool {
    let mut casts = tree
        .lines()
        .filter_map(|line| line.split_once("Cast(")?.1.split_once(" -> "));
    casts.any(|(from, to)| to.strip_suffix(')') == Some(from))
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
    let query = match &statement.kind {
        StatementKind::Query(statement) => &statement.query,
        StatementKind::CreateTable(create) if create.scope == CreateScope::Default => {
            create.query.as_ref()?
        }
        StatementKind::CreateView(create) => create.query.as_ref()?,
        _ => return None,
    };
    let tables = Node::Query(query).catalog_paths();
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
    let Some(typed) = expected.map(catalog::with_bigquery_types) else {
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

    let has_other_types = Some(&typed) != expected;
    let recorded = catalog::with_declared_names(typed);
    let resolved = (Reason::NoError, RESOLVED_SUCCESSFULLY);
    let mut evaluation = Evaluation::new(analyze_case(case, catalog), &recorded, resolved);
    let turns_on_width = match evaluation.reason {
        Some(Reason::WrongTree) => casts_a_type_to_itself(recorded.text()),
        // The type of a graph element names the types of all its properties.
        Some(Reason::NoError) => !recorded.text().contains("GRAPH_"),
        _ => false,
    };
    if turns_on_width && has_other_types {
        evaluation.reason = Some(Reason::CatalogObjectTypeBigQueryLacks);
        evaluation.actual.clear();
        return evaluation;
    }
    let ours = &evaluation.actual;
    if evaluation.reason == Some(Reason::WrongTree)
        && config.shared_column_id_sequence
        && erase_column_ids(recorded.text()) == erase_column_ids(ours)
    {
        evaluation.reason = Some(Reason::SharedColumnIdSequence);
    } else if evaluation.reason.is_some()
        && let Some(missing) = name_not_found(ours)
    {
        if missing.is_listed() && missing.is_found_in(&recorded, &case.sql) {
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
const NOT_FOUND: [(&str, &str, Option<Reason>); 6] = [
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
    ("Type not found: ", "type", None),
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

#[test]
fn every_missing_object_is_in_the_corpus() {
    let cases = corpus::read(&crate::analyzer::testdata_dir());
    let sql: Vec<_> = cases.iter().map(|case| case.sql.replace('`', "")).collect();
    let unused: Vec<_> = catalog::MISSING
        .iter()
        .map(|object| object.name)
        .filter(|name| !sql.iter().any(|sql| uses_word(sql, name)))
        .collect();
    assert_eq!(unused, [""; 0]);
}
