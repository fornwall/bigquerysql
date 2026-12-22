use super::BuiltinCall;
use crate::analyzer::Analyzer;
use crate::ascii::EqIgnoreCase as _;
use crate::bigquery::deferred_errors::ErrorPriority;
use crate::catalog::{
    CatalogError, Column, TableValuedFunctionArgument as Argument, TableValuedFunctionResult,
    TableValuedFunctionSignature, VectorSearchEmbedding,
};
use crate::error::{Error, Result};
use crate::resolved as r;
use crate::types::{StructField, Type};

const COLUMN_TO_SEARCH: usize = 1;
const QUERY: usize = 2;
const QUERY_COLUMN: usize = 3;
const QUERY_VALUE: usize = 4;
const LEXICAL_COLUMNS: usize = 5;
const LEXICAL_VALUE: usize = 6;
const TOP_K: usize = 7;
const DISTANCE_TYPE: usize = 8;
const OPTIONS: usize = 9;

pub(super) fn signature() -> TableValuedFunctionSignature {
    TableValuedFunctionSignature {
        arguments: vec![
            Argument::any_relation(),
            Argument::scalar("column_to_search", Type::String).positional_only(),
            Argument::any_relation().optional(None),
            Argument::scalar("query_column_to_search", Type::String).optional(Some(r::Value::Null)),
            Argument::any_scalar()
                .with_name("query_value")
                .optional(None)
                .named_only(),
            Argument::scalar("lexical_search_columns", Type::Array(Type::String.into()))
                .optional(Some(r::Value::Null))
                .named_only(),
            Argument::scalar("lexical_search_query_value", Type::String)
                .optional(Some(r::Value::Null))
                .named_only(),
            Argument::scalar("top_k", Type::Int64)
                .optional(Some(r::Value::Int64(10)))
                .named_only(),
            Argument::scalar("distance_type", Type::String)
                .optional(Some(r::Value::Null))
                .named_only(),
            Argument::scalar("options", Type::String)
                .optional(Some(r::Value::Null))
                .named_only(),
        ],
        result: TableValuedFunctionResult::AnyRelation,
    }
}

impl<'a> BuiltinCall<'a> {
    fn query_columns(&self) -> Option<&'a [Column]> {
        match &self.bound.concrete[QUERY] {
            r::ConcreteTvfArgument::Relation(columns) => Some(columns),
            _ => None,
        }
    }

    fn is_specified(&self, index: usize) -> bool {
        !matches!(self.bound.arguments[index], r::TvfArgument::Omitted)
            && self.literal(index) != Some(&r::Value::Null)
    }

    fn check_literal_or_parameter(
        &self,
        index: usize,
        name: &str,
    ) -> std::result::Result<(), String> {
        match self.expr(index) {
            None | Some(r::Expr::Literal { .. } | r::Expr::Parameter { .. }) => Ok(()),
            Some(_) => Err(format!(
                "Invalid {name} argument of VECTOR_SEARCH, should be a literal value or query \
                 parameter"
            )),
        }
    }
}

pub(super) fn resolve(analyzer: &mut Analyzer<'_>, call: &BuiltinCall<'_>) -> Result<Vec<Column>> {
    let is_omitted = |index: usize| matches!(call.bound.arguments[index], r::TvfArgument::Omitted);
    if call.tvf.args.len() == 2 && is_omitted(QUERY) && is_omitted(QUERY_VALUE) {
        return Err(call.error("VECTOR_SEARCH expects at least 3 arguments but 2 was passed."));
    }
    if let Err(error) = check(call) {
        analyzer
            .deferred_errors
            .defer_error(ErrorPriority::BuiltinTvf, error);
    }
    let (_, base) = call.input();
    let mut result = Vec::with_capacity(3);
    if let Some(query) = call.query_columns() {
        result.push(struct_column("query", query));
    }
    result.push(struct_column("base", base));
    result.push(Column::new("distance", Type::Float64));
    Ok(result)
}

/// Checks what BigQuery checks after resolution.
fn check(call: &BuiltinCall<'_>) -> Result<()> {
    let (relation, base) = call.input();
    let generation = call
        .string(COLUMN_TO_SEARCH)
        .and_then(|name| column_named(base, name))
        .filter(|column| is_generated_embedding(column.ty()))
        .map(|column| match source_table(&relation.scan) {
            Some(table) => generation_metadata(table, column.name()),
            None => Err(CatalogError::NotFound),
        });
    let is_generated = match &generation {
        Some(Ok(metadata)) => Some(metadata.is_some()),
        _ => None,
    };
    check_arguments(call, is_generated)
        .map_err(|reason| Error::bigquery_restriction(None, reason))?;
    if let Some(r::Value::Array(values)) = call.literal(LEXICAL_COLUMNS)
        && values.contains(&r::Value::Null)
    {
        return Err(Error::unsupported(
            "VECTOR_SEARCH with a NULL lexical column name (BigQuery's error for it is not known)",
        ));
    }
    if is_generated == Some(true) && !has_generated_query_input(call) {
        return Err(Error::unsupported(
            "VECTOR_SEARCH generated embedding input rejection diagnostics have not been measured",
        ));
    }
    match generation {
        Some(Err(CatalogError::Failed(message))) => Err(Error::from_catalog_failure(None, message)),
        Some(Err(CatalogError::NotFound)) => Err(Error::unsupported(
            "VECTOR_SEARCH generation metadata is unavailable from the catalog",
        )),
        Some(Ok(_)) | None => Ok(()),
    }
}

fn generation_metadata(
    table: &r::TableScan,
    column: &str,
) -> std::result::Result<Option<VectorSearchEmbedding>, CatalogError> {
    let metadata = table.table.vector_search_embedding(column)?;
    if let Some(metadata) = &metadata
        && !column_named(table.table.columns(), &metadata.embedding_column)
            .is_some_and(|column| is_embedding_result(column.ty()))
    {
        return Err(CatalogError::Failed(
            format!(
                "VECTOR_SEARCH catalog generation metadata names an absent or invalid embedding \
             column: {}",
                metadata.embedding_column
            )
            .into(),
        ));
    }
    Ok(metadata)
}

fn column_named<'a>(columns: &'a [Column], name: &str) -> Option<&'a Column> {
    columns
        .iter()
        .find(|column| column.name().eq_ignore_case(name))
}

fn struct_column(name: &str, columns: &[Column]) -> Column {
    Column::new(
        name,
        Type::Struct(
            columns
                .iter()
                .map(|column| StructField::named(column.name(), column.ty().clone()))
                .collect::<Vec<_>>()
                .into(),
        ),
    )
}

fn is_vector(ty: &Type) -> bool {
    matches!(ty, Type::Array(element) if **element == Type::Float64)
}

/// Whether a query of this type can search a column, which generates its embeddings from the
/// source values or not.
fn is_query_input(ty: &Type, generated: bool) -> bool {
    is_vector(ty) || (generated && is_generated_embedding(ty))
}

/// Whether the query column is known without `query_column_to_search`: a usable column with the
/// name of the searched one, or else the only usable column.
fn has_default_query_column(query: &[Column], searched: Option<&str>, generated: bool) -> bool {
    let usable: Vec<_> = query
        .iter()
        .filter(|column| is_query_input(column.ty(), generated))
        .collect();
    let is_searched =
        |column: &&Column| searched.is_some_and(|searched| column.name().eq_ignore_case(searched));
    usable.len() == 1 || usable.iter().any(is_searched)
}

fn has_generated_query_input(call: &BuiltinCall<'_>) -> bool {
    match (call.query_columns(), call.string(QUERY_COLUMN)) {
        (Some(query), Some(name)) => {
            column_named(query, name).is_none_or(|column| is_query_input(column.ty(), true))
        }
        (Some(query), None) => has_default_query_column(query, call.string(COLUMN_TO_SEARCH), true),
        (None, _) => {
            !call.is_specified(QUERY_VALUE)
                || call
                    .expr(QUERY_VALUE)
                    .is_none_or(|value| is_query_input(value.ty(), true))
        }
    }
}

fn is_embedding_result(ty: &Type) -> bool {
    matches!(ty, Type::Struct(fields) if fields.len() == 2
        && fields[0].name.as_deref().is_some_and(|name| name.eq_ignore_case("result"))
        && is_vector(&fields[0].ty)
        && fields[1].name.as_deref().is_some_and(|name| name.eq_ignore_case("status"))
        && fields[1].ty == Type::String)
}

fn is_generated_embedding(ty: &Type) -> bool {
    if ty == &Type::String {
        return true;
    }
    let Type::Struct(fields) = ty else {
        return false;
    };
    fields.len() == 4
        && fields
            .iter()
            .zip([
                ("uri", Type::String),
                ("version", Type::String),
                ("authorizer", Type::String),
                ("details", Type::Json),
            ])
            .all(|(field, (name, ty))| {
                field
                    .name
                    .as_ref()
                    .is_some_and(|actual| actual.eq_ignore_case(name))
                    && field.ty == ty
            })
}

fn source_table(mut scan: &r::Scan) -> Option<&r::TableScan> {
    loop {
        match scan {
            r::Scan::Table(table) => return Some(table),
            r::Scan::Project(project) => scan = &project.input,
            r::Scan::Filter(filter) => scan = &filter.input,
            _ => return None,
        }
    }
}

fn check_arguments(
    call: &BuiltinCall<'_>,
    is_generated: Option<bool>,
) -> std::result::Result<(), String> {
    let (relation, base) = call.input();
    check_base_query(&relation.scan)?;
    for (column, resolved) in base.iter().zip(&relation.argument_column_list) {
        if column.name() != &*resolved.name {
            return Err(renamed_base_column(column.name()));
        }
    }
    call.check_literal_or_parameter(COLUMN_TO_SEARCH, "column_to_search")?;
    if !call.is_specified(COLUMN_TO_SEARCH) {
        return Err("2nd argument of VECTOR_SEARCH must be specified.".into());
    }
    let searched = call.string(COLUMN_TO_SEARCH);
    let mut generated = false;
    if let Some(name) = searched {
        if name.contains('.') {
            return Err(
                "Nested column_to_search argument of VECTOR_SEARCH is not supported.".into(),
            );
        }
        let column = column_named(base, name)
            .ok_or_else(|| format!("{name} should exist in 1st argument of VECTOR_SEARCH."))?;
        generated = is_generated_embedding(column.ty());
        if generated && is_generated == Some(false) {
            return Err(format!(
                "No generation expression found for the column_to_search: {name}."
            ));
        }
        if !generated && !is_vector(column.ty()) {
            return Err(format!(
                "column_to_search argument of VECTOR_SEARCH: {name} should be of type \
                 ARRAY<FLOAT64>, STRING, or ObjectRef."
            ));
        }
    }
    check_lexical_columns(call, base)?;
    for (index, name) in [
        (QUERY_COLUMN, "query_column_to_search"),
        (LEXICAL_VALUE, "lexical_search_query_value"),
        (TOP_K, "top_k"),
        (DISTANCE_TYPE, "distance_type"),
        (OPTIONS, "options"),
    ] {
        call.check_literal_or_parameter(index, name)?;
        if matches!(index, LEXICAL_VALUE | DISTANCE_TYPE) && call.string(index) == Some("") {
            return Err(format!("{name} argument of VECTOR_SEARCH cannot be empty."));
        }
    }
    if let Some(distance) = call.string(DISTANCE_TYPE)
        && !["EUCLIDEAN", "COSINE", "DOT_PRODUCT"]
            .iter()
            .any(|supported| distance.eq_ignore_case(supported))
    {
        return Err(format!(
            "distance_type argument of VECTOR_SEARCH should be one of: EUCLIDEAN, COSINE, \
             DOT_PRODUCT. Got {distance}."
        ));
    }
    if let Some(options) = call.string(OPTIONS) {
        check_options(options)?;
    }

    let query = call.query_columns();
    let query_error = match (query, call.string(QUERY_COLUMN), searched) {
        (Some(query), Some(name), _) => {
            if name.contains('.') {
                return Err(
                    "Nested query_column_to_search argument of VECTOR_SEARCH is not supported."
                        .into(),
                );
            }
            let column = column_named(query, name)
                .ok_or_else(|| format!("{name} should exist in 3rd argument of VECTOR_SEARCH."))?;
            (!is_query_input(column.ty(), generated)).then(|| {
                format!(
                    "query_column_to_search argument of VECTOR_SEARCH: {name} should be of type \
                     ARRAY<FLOAT64>."
                )
            })
        }
        (Some(query), None, Some(name))
            if !has_default_query_column(query, searched, generated) =>
        {
            Some(format!(
                "One and only one column of ARRAY<FLOAT64> type should exist in 3rd argument of \
                 VECTOR_SEARCH when query_column_to_search is not specified and no ARRAY<FLOAT64> \
                 column with the same name as {name} exists in the 3rd argument."
            ))
        }
        _ => None,
    };
    // `check` reports a query that a generated embedding cannot take.
    match query_error {
        Some(_) if generated => return Ok(()),
        Some(error) => return Err(error),
        None => {}
    }

    let has_query_value = call.is_specified(QUERY_VALUE);
    if query.is_some() && has_query_value {
        return Err(
            "Exactly one of query_value and query data subquery should be specified.".into(),
        );
    }
    if query.is_none() && !has_query_value {
        return Err(
            "One of the query data subquery or query_value of VECTOR_SEARCH must be specified."
                .into(),
        );
    }
    if has_query_value {
        if call.is_specified(QUERY_COLUMN) {
            return Err(
                "query_column_to_search is not allowed when query_value is specified.".into(),
            );
        }
        if call
            .expr(QUERY_VALUE)
            .is_some_and(|value| !is_query_input(value.ty(), generated))
        {
            if generated {
                return Ok(());
            }
            return Err("query_value must be of type ARRAY<FLOAT64>".into());
        }
    }
    let error = match (
        has_query_value,
        call.is_specified(LEXICAL_COLUMNS),
        call.is_specified(LEXICAL_VALUE),
    ) {
        (false, true, _) => {
            "lexical_search_columns is not supported when query_value is not specified."
        }
        (false, false, true) => {
            "lexical_search_query_value is not supported when query_value is not specified."
        }
        (true, true, false) => {
            "lexical_search_query_value is required when both query_value and \
             lexical_search_columns are specified."
        }
        (true, false, true) => {
            "lexical_search_columns is required when lexical_search_query_value is specified."
        }
        (_, false, false) | (true, true, true) => return Ok(()),
    };
    Err(error.into())
}

fn check_lexical_columns(
    call: &BuiltinCall<'_>,
    base: &[Column],
) -> std::result::Result<(), String> {
    call.check_literal_or_parameter(LEXICAL_COLUMNS, "lexical_search_columns")?;
    let Some(r::Value::Array(columns)) = call.literal(LEXICAL_COLUMNS) else {
        return Ok(());
    };
    if columns.is_empty() {
        return Err("Argument lexical_search_columns in VECTOR_SEARCH cannot be empty.".into());
    }
    for name in columns {
        let r::Value::String(name) = name else {
            return Ok(());
        };
        if name.contains('.') {
            return Err(
                "Nested columns are not supported in lexical_search_columns argument of \
                 VECTOR_SEARCH."
                    .into(),
            );
        }
        let column = column_named(base, name).ok_or(
            "Columns provided in lexical_search_columns should exist in the 1st argument of \
             VECTOR_SEARCH.",
        )?;
        if *column.ty() != Type::String {
            return Err(format!(
                "Columns in lexical_search_columns of VECTOR_SEARCH should be of type STRING but \
                 '{name}' is of type {}.",
                column.ty()
            ));
        }
    }
    Ok(())
}

fn renamed_base_column(name: &str) -> String {
    format!("Column names in the 1st argument query for VECTOR_SEARCH cannot be renamed: {name}")
}

fn check_base_query(mut scan: &r::Scan) -> std::result::Result<(), String> {
    const UNSUPPORTED_PATTERN: &str =
        "Unsupported query pattern in the 1st argument query for VECTOR_SEARCH.";
    let mut has_project = false;
    loop {
        scan = match scan {
            r::Scan::Table(_) => return Ok(()),
            r::Scan::Project(_) if has_project => return Err(UNSUPPORTED_PATTERN.into()),
            r::Scan::Project(project) => {
                has_project = true;
                for computed in &project.exprs {
                    match &computed.expr {
                        r::Expr::ColumnRef { column, .. } => {
                            if computed.column.name != column.name {
                                return Err(renamed_base_column(&computed.column.name));
                            }
                        }
                        _ => {
                            return Err(
                                "Columns with functions or nested field expressions are not \
                                 allowed in the 1st argument query for VECTOR_SEARCH."
                                    .into(),
                            );
                        }
                    }
                }
                &project.input
            }
            r::Scan::Filter(filter) => &filter.input,
            r::Scan::Join(_) => return Err(UNSUPPORTED_PATTERN.into()),
            _ => {
                return Err(
                    "Only SELECT expressions and WHERE clauses are allowed in the 1st argument \
                     query for VECTOR_SEARCH."
                        .into(),
                );
            }
        };
    }
}

fn check_options(options: &str) -> std::result::Result<(), String> {
    if options.is_empty() {
        return Err("options argument of VECTOR_SEARCH cannot be empty.".into());
    }
    let malformed = || format!("Malformated options: {options}");
    let mut brute_force = false;
    let mut fraction = None;
    for (name, value) in crate::encoding::json::object_fields(options).map_err(|_| malformed())? {
        match (name.as_str(), value.as_str()) {
            ("use_brute_force" | "useBruteForce", "true") => brute_force = true,
            ("use_brute_force" | "useBruteForce", "false" | "null")
            | ("fraction_lists_to_search" | "fractionListsToSearch", "null") => {}
            ("fraction_lists_to_search" | "fractionListsToSearch", value) => {
                let number = value
                    .strip_prefix('"')
                    .and_then(|value| value.strip_suffix('"'))
                    .unwrap_or(value);
                fraction = Some(number.parse::<f64>().map_err(|_| malformed())?);
            }
            _ => return Err(malformed()),
        }
    }
    match fraction {
        Some(_) if brute_force => Err(
            "fraction_lists_to_search should not be specified when use_brute_force is set.".into(),
        ),
        Some(fraction) if fraction <= 0.0 || fraction > 1.0 => Err(format!(
            "fraction_lists_to_search in options of VECTOR_SEARCH should be in the range of \
             (0, 1]. Got {fraction}."
        )),
        _ => Ok(()),
    }
}
