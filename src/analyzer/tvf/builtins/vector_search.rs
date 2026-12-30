use super::Arguments;
use crate::ascii::AsciiCase as _;
use crate::catalog::{
    Column, TableKind, TableValuedFunctionArgument as Argument,
    TableValuedFunctionArgumentKind as Kind,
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
const MAX_DISTANCE: usize = 9;
const OPTIONS: usize = 10;

pub(super) fn declared() -> Vec<Argument> {
    vec![
        Argument::new(Kind::AnyRelation),
        Argument::scalar("column_to_search", Type::String).positional_only(),
        Argument::new(Kind::AnyRelation).optional(None),
        Argument::scalar("query_column_to_search", Type::String).optional(Some(r::Value::Null)),
        Argument::new(Kind::AnyScalar)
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
        Argument::scalar("max_distance", Type::Float64)
            .optional(Some(r::Value::Null))
            .named_only(),
        Argument::scalar("options", Type::String)
            .optional(Some(r::Value::Null))
            .named_only(),
    ]
}

impl<'a> Arguments<'a> {
    fn query_columns(self) -> Option<&'a [Column]> {
        self.0[QUERY].as_relation().map(|query| &query.schema[..])
    }

    fn is_specified(self, index: usize) -> bool {
        !matches!(self.0[index], r::TvfArgument::Omitted)
            && self.literal(index) != Some(&r::Value::Null)
    }

    fn check_literal_or_parameter(self, index: usize, name: &str) -> Result<()> {
        match self.expr(index) {
            None | Some(r::Expr::Literal { .. } | r::Expr::Parameter { .. }) => Ok(()),
            Some(_) => reject!(
                "Invalid {name} argument of VECTOR_SEARCH, should be a literal value or query \
                 parameter"
            ),
        }
    }
}

pub(super) fn resolve(call: Arguments<'_>, written: usize) -> Result<Vec<Column>> {
    let is_omitted = |index: usize| matches!(call.0[index], r::TvfArgument::Omitted);
    if written == 2 && is_omitted(QUERY) && is_omitted(QUERY_VALUE) {
        reject!("VECTOR_SEARCH expects at least 3 arguments but 2 was passed.");
    }
    let base = &call.input().schema;
    let mut result = Vec::with_capacity(3);
    if let Some(query) = call.query_columns() {
        result.push(struct_column("query", query));
    }
    result.push(struct_column("base", base));
    result.push(Column::new("distance", Type::Float64));
    Ok(result)
}

fn column_named<'a>(columns: &'a [Column], name: &str) -> Option<&'a Column> {
    columns
        .iter()
        .find(|column| column.name.eq_ignore_case(name))
}

fn struct_column(name: &str, columns: &[Column]) -> Column {
    Column::new(
        name,
        Type::Struct(
            columns
                .iter()
                .map(|column| StructField::named(&*column.name, column.ty.clone()))
                .collect::<Vec<_>>()
                .into(),
        ),
    )
}

fn is_vector(ty: &Type) -> bool {
    matches!(ty, Type::Array(element) if **element == Type::Float64)
}

/// Whether this is the type of a generated embedding with its status.
fn is_vector_with_status(ty: &Type) -> bool {
    let Type::Struct(fields) = ty else {
        return false;
    };
    matches!(&fields[..], [vector, status] if is_vector(&vector.ty) && status.ty == Type::String)
}

/// Whether a query of this type can search a column, which generates its embeddings from the
/// source values or not.
fn is_query_input(ty: &Type, generated: bool) -> bool {
    is_vector(ty) || (generated && is_generated_embedding(ty))
}

/// Whether the query column is known without `query_column_to_search`: a usable column with the
/// name of the searched one, or else the only usable column.
fn has_default_query_column(query: &[Column], searched: &str, generated: bool) -> bool {
    let mut usable = query
        .iter()
        .filter(|column| is_query_input(&column.ty, generated));
    usable.clone().count() == 1 || usable.any(|column| column.name.eq_ignore_case(searched))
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

pub(super) fn check(call: Arguments<'_>) -> Result<()> {
    let relation = call.input();
    let base = &relation.schema;
    let table = check_base_query(&relation.scan)?;
    for (column, resolved) in base.iter().zip(&relation.argument_column_list) {
        if column.name != resolved.name {
            return Err(renamed_base_column(&column.name));
        }
    }
    call.check_literal_or_parameter(COLUMN_TO_SEARCH, "column_to_search")?;
    if !call.is_specified(COLUMN_TO_SEARCH) {
        reject!("2nd argument of VECTOR_SEARCH must be specified.");
    }
    let searched = call.string(COLUMN_TO_SEARCH);
    let mut generated = false;
    if let Some(name) = searched {
        if name.is_empty() {
            reject!("column_to_search argument of VECTOR_SEARCH cannot be empty.");
        }
        if name.contains('.') {
            reject!("Nested column_to_search argument of VECTOR_SEARCH is not supported.");
        }
        let Some(column) = column_named(base, name) else {
            reject!("Column {name} should exist in the 1st argument of VECTOR_SEARCH.");
        };
        generated = is_generated_embedding(&column.ty);
        let mut embedded = table.table.embedded_columns.iter();
        if generated && !embedded.any(|embedded| embedded.eq_ignore_case(name)) {
            reject!("No generation expression found for the column_to_search: {name}.");
        }
        if is_vector_with_status(&column.ty) {
            return Err(Error::unsupported(
                "VECTOR_SEARCH in a column of type STRUCT<ARRAY<FLOAT64>, STRING>",
            ));
        }
        if !generated && !is_vector(&column.ty) {
            reject!(
                "column_to_search argument of VECTOR_SEARCH: {} should be of type ARRAY<FLOAT64>, \
                 STRING, ObjectRef, or STRUCT<ARRAY<FLOAT64>, STRING>.",
                column.name
            );
        }
    }
    check_lexical_columns(call, base)?;
    for (index, name) in [
        (QUERY_COLUMN, "query_column_to_search"),
        (LEXICAL_VALUE, "lexical_search_query_value"),
        (TOP_K, "top_k"),
        (DISTANCE_TYPE, "distance_type"),
        (MAX_DISTANCE, "max_distance"),
        (OPTIONS, "options"),
    ] {
        call.check_literal_or_parameter(index, name)?;
        match (index, call.string(index)) {
            (QUERY_COLUMN | LEXICAL_VALUE | DISTANCE_TYPE | OPTIONS, Some("")) => {
                reject!("{name} argument of VECTOR_SEARCH cannot be empty.");
            }
            (DISTANCE_TYPE, Some(distance))
                if !["EUCLIDEAN", "COSINE", "DOT_PRODUCT"]
                    .iter()
                    .any(|supported| distance.eq_ignore_case(supported)) =>
            {
                reject!(
                    "distance_type argument of VECTOR_SEARCH should be one of: EUCLIDEAN, COSINE, \
                     DOT_PRODUCT. Got {distance}."
                );
            }
            (OPTIONS, Some(options)) => check_options(options)?,
            _ => {}
        }
    }
    let unusable_query = |error: Error| {
        if !generated {
            return error;
        }
        Error::unsupported(
            "VECTOR_SEARCH generated embedding input rejection diagnostics have not been measured",
        )
    };

    let query = call.query_columns();
    match (query, call.string(QUERY_COLUMN), searched) {
        (Some(query), Some(name), _) => {
            if name.contains('.') {
                reject!(
                    "Nested query_column_to_search argument of VECTOR_SEARCH is not supported."
                );
            }
            let Some(column) = column_named(query, name) else {
                reject!("{name} should exist in 3rd argument of VECTOR_SEARCH.");
            };
            if !is_query_input(&column.ty, generated) {
                return Err(unusable_query(invalid!(
                    "query_column_to_search argument of VECTOR_SEARCH: {name} should be of type \
                     ARRAY<FLOAT64>."
                )));
            }
        }
        (Some(query), None, Some(name)) if !has_default_query_column(query, name, generated) => {
            return Err(unusable_query(invalid!(
                "One and only one column of ARRAY<FLOAT64> type should exist in 3rd argument of \
                 VECTOR_SEARCH when query_column_to_search is not specified and no ARRAY<FLOAT64> \
                 column with the same name as {name} exists in the 3rd argument."
            )));
        }
        _ => {}
    }

    let has_query_value = call.is_specified(QUERY_VALUE);
    match (query, has_query_value) {
        (Some(_), true) => {
            reject!("Exactly one of query_value and query data subquery should be specified.");
        }
        (None, false) => reject!(
            "One of the query data subquery or query_value of VECTOR_SEARCH must be specified."
        ),
        _ => {}
    }
    if has_query_value {
        if call.is_specified(QUERY_COLUMN) {
            reject!("query_column_to_search is not allowed when query_value is specified.");
        }
        let value = call.expr(QUERY_VALUE);
        if value.is_some_and(|value| !is_query_input(value.ty(), generated)) {
            let error = invalid!("query_value must be of type ARRAY<FLOAT64>");
            return Err(unusable_query(error));
        }
    }
    match (
        has_query_value,
        call.is_specified(LEXICAL_COLUMNS),
        call.is_specified(LEXICAL_VALUE),
    ) {
        (false, true, _) => {
            reject!("lexical_search_columns is not supported when query_value is not specified.")
        }
        (false, false, true) => reject!(
            "lexical_search_query_value is not supported when query_value is not specified."
        ),
        (true, true, false) => reject!(
            "lexical_search_query_value is required when both query_value and \
             lexical_search_columns are specified."
        ),
        (true, false, true) => reject!(
            "lexical_search_columns is required when lexical_search_query_value is specified."
        ),
        (_, false, false) | (true, true, true) => Ok(()),
    }
}

fn check_lexical_columns(call: Arguments<'_>, base: &[Column]) -> Result<()> {
    call.check_literal_or_parameter(LEXICAL_COLUMNS, "lexical_search_columns")?;
    let Some(r::Value::Array(columns)) = call.literal(LEXICAL_COLUMNS) else {
        return Ok(());
    };
    if columns.is_empty() {
        reject!("Argument lexical_search_columns in VECTOR_SEARCH cannot be empty.");
    }
    for name in columns {
        let r::Value::String(name) = name else {
            return Err(Error::unsupported(
                "VECTOR_SEARCH with a NULL lexical column name, which BigQuery answers with an \
                 internal error",
            ));
        };
        if name.contains('.') {
            reject!(
                "Nested columns are not supported in lexical_search_columns argument of \
                 VECTOR_SEARCH."
            );
        }
        let Some(column) = column_named(base, name) else {
            reject!(
                "Columns provided in lexical_search_columns should exist in the 1st argument of \
                 VECTOR_SEARCH."
            );
        };
        if column.ty != Type::String {
            reject!(
                "Columns in lexical_search_columns of VECTOR_SEARCH should be of type STRING but \
                 '{name}' is of type {}.",
                column.ty
            );
        }
    }
    Ok(())
}

fn renamed_base_column(name: &str) -> Error {
    invalid!("Column names in the 1st argument query for VECTOR_SEARCH cannot be renamed: {name}")
}

/// The table that the first argument reads, through a list of columns and filters at most.
fn check_base_query(mut scan: &r::Scan) -> Result<&r::TableScan> {
    let mut has_project = false;
    loop {
        scan = match scan {
            r::Scan::Table(scan) if scan.table.kind == TableKind::View => reject!(
                "Only SELECT expressions and WHERE clauses are allowed in the 1st argument for \
                 VECTOR_SEARCH. Logical views are not supported yet."
            ),
            r::Scan::Table(table) => return Ok(table),
            r::Scan::Project(project) if !has_project => {
                has_project = true;
                for computed in &project.exprs {
                    let r::Expr::ColumnRef { column, .. } = &computed.expr else {
                        reject!(
                            "Columns with functions or nested field expressions are not allowed in \
                             the 1st argument query for VECTOR_SEARCH."
                        );
                    };
                    if computed.column.name != column.name {
                        return Err(renamed_base_column(&computed.column.name));
                    }
                }
                &project.input
            }
            r::Scan::Filter(filter) => &filter.input,
            r::Scan::Project(_) | r::Scan::Join(_) => {
                reject!("Unsupported query pattern in the 1st argument query for VECTOR_SEARCH.")
            }
            _ => reject!(
                "Only SELECT expressions and WHERE clauses are allowed in the 1st argument query \
                 for VECTOR_SEARCH."
            ),
        };
    }
}

fn check_options(options: &str) -> Result<()> {
    let malformed = || invalid!("Malformated options: {options}");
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
        Some(_) if brute_force => {
            reject!("fraction_lists_to_search should not be specified when use_brute_force is set.")
        }
        Some(fraction) if fraction <= 0.0 || fraction > 1.0 => reject!(
            "fraction_lists_to_search in options of VECTOR_SEARCH should be in the range of (0, \
             1]. Got {fraction}."
        ),
        _ => Ok(()),
    }
}
