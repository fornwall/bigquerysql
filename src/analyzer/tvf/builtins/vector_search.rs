use crate::analyzer::Analyzer;
use crate::ast;
use crate::catalog::{
    CatalogError, Column, TableValuedFunctionArgument as Argument, TableValuedFunctionResult,
    TableValuedFunctionSignature, VectorSearchEmbedding,
};
use crate::error::{Error, Result};
use crate::product::rejection_priority::RejectionPriority;
use crate::resolved as r;
use crate::resolved::BuiltinTableValuedFunction as B;
use crate::types::{StructField, Type};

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

pub(super) fn resolve(
    analyzer: &mut Analyzer<'_>,
    tvf: &ast::Tvf,
    arguments: &[r::TvfArgument],
    concrete: &[r::ConcreteTvfArgument],
) -> Result<Vec<Column>> {
    if tvf.args.len() == 2
        && matches!(arguments.get(2), Some(r::TvfArgument::Omitted))
        && matches!(arguments.get(4), Some(r::TvfArgument::Omitted))
    {
        return Err(super::invalid(
            tvf,
            B::VectorSearch,
            "VECTOR_SEARCH expects at least 3 arguments but 2 was passed.",
        ));
    }
    let base = relation_columns(&concrete[0]);
    let query = concrete.get(2).and_then(|arg| match arg {
        r::ConcreteTvfArgument::Relation(columns) => Some(columns.as_slice()),
        _ => None,
    });
    let generated_column = string(&concrete[1]).and_then(|name| {
        base.iter()
            .find(|column| column.name().eq_ignore_ascii_case(name))
            .filter(|column| generated_embedding_type(column.ty()))
    });
    let generation_metadata = generated_column.map(|column| {
        source_table(
            &arguments[0]
                .as_relation()
                .expect("the signature requires a relation")
                .scan,
        )
        .map_or(Err(CatalogError::NotFound), |table| {
            checked_generation_metadata(table, column.name())
        })
    });
    let generation = generation_metadata
        .as_ref()
        .and_then(|metadata| metadata.as_ref().ok())
        .map(Option::is_some);
    if let Some(reason) = service_error(arguments, concrete, base, query, generation) {
        analyzer
            .collected_rejections
            .note(RejectionPriority::BuiltinTvf, reason);
    } else if let Some(r::Value::Array(values)) = literal(&concrete[5])
        && values.contains(&r::Value::Null)
    {
        analyzer.collected_rejections.note_error(
            RejectionPriority::BuiltinTvf,
            Error::unsupported(
                "VECTOR_SEARCH NULL lexical column names have no established service diagnostic",
            ),
        );
    } else if generation == Some(true) && generated_query_needs_diagnostic(concrete, query) {
        analyzer.collected_rejections.note_error(
            RejectionPriority::BuiltinTvf,
            Error::unsupported(
                "VECTOR_SEARCH generated embedding input rejection diagnostics have not been \
                 measured",
            ),
        );
    } else if let Some(Err(error)) = generation_metadata {
        let error = match error {
            CatalogError::Failed(message) => Error::from_catalog_failure(None, message),
            CatalogError::NotFound => Error::unsupported(
                "VECTOR_SEARCH generation metadata is unavailable from the catalog",
            ),
        };
        analyzer
            .collected_rejections
            .note_error(RejectionPriority::BuiltinTvf, error);
    }
    let mut result = Vec::with_capacity(3);
    if let Some(query) = query {
        result.push(struct_column("query", query));
    }
    result.push(struct_column("base", base));
    result.push(Column::new("distance", Type::Float64));
    Ok(result)
}

fn checked_generation_metadata(
    table: &r::TableScan,
    column: &str,
) -> std::result::Result<Option<VectorSearchEmbedding>, CatalogError> {
    let metadata = table.table.vector_search_embedding(column)?;
    if let Some(metadata) = &metadata
        && !table
            .table
            .columns()
            .iter()
            .find(|column| {
                column
                    .name()
                    .eq_ignore_ascii_case(&metadata.embedding_column)
            })
            .is_some_and(|column| embedding_result_type(column.ty()))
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

fn relation_columns(argument: &r::ConcreteTvfArgument) -> &[Column] {
    match argument {
        r::ConcreteTvfArgument::Relation(columns) => columns,
        _ => unreachable!("the signature requires a relation"),
    }
}

fn literal(argument: &r::ConcreteTvfArgument) -> Option<&r::Value> {
    match argument {
        r::ConcreteTvfArgument::Scalar { literal_value, .. } => literal_value.as_ref(),
        _ => None,
    }
}

fn string(argument: &r::ConcreteTvfArgument) -> Option<&str> {
    match literal(argument) {
        Some(r::Value::String(value)) => Some(value),
        _ => None,
    }
}

fn specified(argument: &r::ConcreteTvfArgument) -> bool {
    !matches!(argument, r::ConcreteTvfArgument::Omitted)
        && !matches!(literal(argument), Some(r::Value::Null))
}

fn literal_or_parameter(argument: &r::TvfArgument) -> bool {
    matches!(
        argument,
        r::TvfArgument::Omitted
            | r::TvfArgument::Expr(r::Expr::Literal { .. } | r::Expr::Parameter { .. })
    )
}

fn vector(ty: &Type) -> bool {
    matches!(ty, Type::Array(element) if **element == Type::Float64)
}

fn query_input_type(ty: &Type, generated_embedding: bool) -> bool {
    vector(ty) || (generated_embedding && generated_embedding_type(ty))
}

fn embedding_result_type(ty: &Type) -> bool {
    matches!(ty, Type::Struct(fields) if fields.len() == 2
        && fields[0].name.as_deref().is_some_and(|name| name.eq_ignore_ascii_case("result"))
        && vector(&fields[0].ty)
        && fields[1].name.as_deref().is_some_and(|name| name.eq_ignore_ascii_case("status"))
        && fields[1].ty == Type::String)
}

fn generated_query_needs_diagnostic(
    concrete: &[r::ConcreteTvfArgument],
    query: Option<&[Column]>,
) -> bool {
    if let Some(query) = query {
        if let Some(name) = string(&concrete[3]) {
            return query
                .iter()
                .find(|column| column.name().eq_ignore_ascii_case(name))
                .is_some_and(|column| !query_input_type(column.ty(), true));
        }
        if let Some(name) = string(&concrete[1])
            && query.iter().any(|column| {
                column.name().eq_ignore_ascii_case(name) && query_input_type(column.ty(), true)
            })
        {
            return false;
        }
        return query
            .iter()
            .filter(|column| query_input_type(column.ty(), true))
            .count()
            != 1;
    }
    let r::ConcreteTvfArgument::Scalar { ty, .. } = &concrete[4] else {
        return false;
    };
    specified(&concrete[4]) && !query_input_type(ty, true)
}

fn generated_embedding_type(ty: &Type) -> bool {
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
                    .is_some_and(|actual| actual.eq_ignore_ascii_case(name))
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

fn service_error(
    arguments: &[r::TvfArgument],
    concrete: &[r::ConcreteTvfArgument],
    base: &[Column],
    query: Option<&[Column]>,
    generation: Option<bool>,
) -> Option<String> {
    let relation = arguments[0]
        .as_relation()
        .expect("the signature requires a relation");
    if let Some(reason) = base_query_error(&relation.scan) {
        return Some(reason);
    }
    for (column, resolved) in base.iter().zip(&relation.argument_column_list) {
        if column.name() != resolved.name.as_ref() {
            return Some(format!(
                "Column names in the 1st argument query for VECTOR_SEARCH cannot be renamed: {}",
                column.name()
            ));
        }
    }
    if !literal_or_parameter(&arguments[1]) {
        return Some(invalid_literal("column_to_search"));
    }
    if !specified(&concrete[1]) {
        return Some("2nd argument of VECTOR_SEARCH must be specified.".into());
    }
    let column_name = string(&concrete[1]);
    let mut generated_embedding = false;
    if let Some(name) = column_name {
        if name.contains('.') {
            return Some(
                "Nested column_to_search argument of VECTOR_SEARCH is not supported.".into(),
            );
        }
        let Some(column) = base
            .iter()
            .find(|column| column.name().eq_ignore_ascii_case(name))
        else {
            return Some(format!(
                "{name} should exist in 1st argument of VECTOR_SEARCH."
            ));
        };
        if !vector(column.ty()) {
            if generated_embedding_type(column.ty()) {
                if generation == Some(false) {
                    return Some(format!(
                        "No generation expression found for the column_to_search: {name}."
                    ));
                }
                generated_embedding = true;
            } else {
                return Some(format!(
                    "column_to_search argument of VECTOR_SEARCH: {name} should be of type \
                     ARRAY<FLOAT64>, STRING, or ObjectRef."
                ));
            }
        }
    }
    if let Some(reason) = lexical_columns_error(&arguments[5], &concrete[5], base) {
        return Some(reason);
    }
    for (offset, name) in [
        (3, "query_column_to_search"),
        (6, "lexical_search_query_value"),
        (7, "top_k"),
        (8, "distance_type"),
        (9, "options"),
    ] {
        if !literal_or_parameter(&arguments[offset]) {
            return Some(invalid_literal(name));
        }
        if matches!(offset, 6 | 8) && string(&concrete[offset]) == Some("") {
            return Some(format!("{name} argument of VECTOR_SEARCH cannot be empty."));
        }
    }
    if let Some(distance) = string(&concrete[8])
        && !["EUCLIDEAN", "COSINE", "DOT_PRODUCT"]
            .iter()
            .any(|supported| distance.eq_ignore_ascii_case(supported))
    {
        return Some(format!(
            "distance_type argument of VECTOR_SEARCH should be one of: EUCLIDEAN, COSINE, \
             DOT_PRODUCT. Got {distance}."
        ));
    }
    if let Some(options) = string(&concrete[9])
        && let Some(reason) = options_error(options)
    {
        return Some(reason);
    }
    let query_column = string(&concrete[3]);
    if let Some(query) = query {
        if let Some(name) = query_column {
            if name.contains('.') {
                return Some(
                    "Nested query_column_to_search argument of VECTOR_SEARCH is not supported."
                        .into(),
                );
            }
            let Some(column) = query
                .iter()
                .find(|column| column.name().eq_ignore_ascii_case(name))
            else {
                return Some(format!(
                    "{name} should exist in 3rd argument of VECTOR_SEARCH."
                ));
            };
            if !query_input_type(column.ty(), generated_embedding) {
                if generated_embedding {
                    return None;
                }
                return Some(format!(
                    "query_column_to_search argument of VECTOR_SEARCH: {name} should be of type \
                     ARRAY<FLOAT64>."
                ));
            }
        } else if let Some(name) = column_name
            && !query.iter().any(|column| {
                column.name().eq_ignore_ascii_case(name)
                    && query_input_type(column.ty(), generated_embedding)
            })
            && query
                .iter()
                .filter(|column| query_input_type(column.ty(), generated_embedding))
                .count()
                != 1
        {
            if generated_embedding {
                return None;
            }
            return Some(format!(
                "One and only one column of ARRAY<FLOAT64> type should exist in 3rd argument of \
                 VECTOR_SEARCH when query_column_to_search is not specified and no ARRAY<FLOAT64> \
                 column with the same name as {name} exists in the 3rd argument."
            ));
        }
    }
    let query_value = specified(&concrete[4]);
    if query.is_some() && query_value {
        return Some(
            "Exactly one of query_value and query data subquery should be specified.".into(),
        );
    }
    if query.is_none() && !query_value {
        return Some(
            "One of the query data subquery or query_value of VECTOR_SEARCH must be specified."
                .into(),
        );
    }
    if query_value {
        if specified(&concrete[3]) {
            return Some(
                "query_column_to_search is not allowed when query_value is specified.".into(),
            );
        }
        if let r::ConcreteTvfArgument::Scalar { ty, .. } = &concrete[4]
            && !query_input_type(ty, generated_embedding)
        {
            if generated_embedding {
                return None;
            }
            return Some("query_value must be of type ARRAY<FLOAT64>".into());
        }
    }
    let lexical_columns = specified(&concrete[5]);
    let lexical_value = specified(&concrete[6]);
    if lexical_columns && !query_value {
        return Some(
            "lexical_search_columns is not supported when query_value is not specified.".into(),
        );
    }
    if lexical_value && !query_value {
        return Some(
            "lexical_search_query_value is not supported when query_value is not specified.".into(),
        );
    }
    if lexical_columns && !lexical_value {
        return Some(
            "lexical_search_query_value is required when both query_value and \
             lexical_search_columns are specified."
                .into(),
        );
    }
    if lexical_value && !lexical_columns {
        return Some(
            "lexical_search_columns is required when lexical_search_query_value is specified."
                .into(),
        );
    }
    None
}

fn invalid_literal(name: &str) -> String {
    format!(
        "Invalid {name} argument of VECTOR_SEARCH, should be a literal value or query parameter"
    )
}

fn lexical_columns_error(
    argument: &r::TvfArgument,
    concrete: &r::ConcreteTvfArgument,
    base: &[Column],
) -> Option<String> {
    if !literal_or_parameter(argument) {
        return Some(invalid_literal("lexical_search_columns"));
    }
    let Some(r::Value::Array(columns)) = literal(concrete) else {
        return None;
    };
    if columns.is_empty() {
        return Some("Argument lexical_search_columns in VECTOR_SEARCH cannot be empty.".into());
    }
    for name in columns {
        let r::Value::String(name) = name else {
            return None;
        };
        if name.contains('.') {
            return Some(
                "Nested columns are not supported in lexical_search_columns argument of \
                 VECTOR_SEARCH."
                    .into(),
            );
        }
        let Some(column) = base
            .iter()
            .find(|column| column.name().eq_ignore_ascii_case(name))
        else {
            return Some(
                "Columns provided in lexical_search_columns should exist in the 1st argument of \
                 VECTOR_SEARCH."
                    .into(),
            );
        };
        if column.ty() != &Type::String {
            return Some(format!(
                "Columns in lexical_search_columns of VECTOR_SEARCH should be of type STRING but \
                 '{name}' is of type {}.",
                column.ty()
            ));
        }
    }
    None
}

fn base_query_error(mut scan: &r::Scan) -> Option<String> {
    let mut has_project = false;
    loop {
        match scan {
            r::Scan::Table(_) => return None,
            r::Scan::Project(project) => {
                if std::mem::replace(&mut has_project, true) {
                    return Some(
                        "Unsupported query pattern in the 1st argument query for VECTOR_SEARCH."
                            .into(),
                    );
                }
                for computed in &project.exprs {
                    match &computed.expr {
                        r::Expr::ColumnRef { column, .. } => {
                            if computed.column.name != column.name {
                                return Some(format!(
                                    "Column names in the 1st argument query for VECTOR_SEARCH \
                                     cannot be renamed: {}",
                                    computed.column.name
                                ));
                            }
                        }
                        _ => {
                            return Some(
                                "Columns with functions or nested field expressions are not \
                                 allowed in the 1st argument query for VECTOR_SEARCH."
                                    .into(),
                            );
                        }
                    }
                }
                scan = &project.input;
            }
            r::Scan::Filter(filter) => scan = &filter.input,
            r::Scan::Join(_) => {
                return Some(
                    "Unsupported query pattern in the 1st argument query for VECTOR_SEARCH.".into(),
                );
            }
            _ => {
                return Some(
                    "Only SELECT expressions and WHERE clauses are allowed in the 1st argument \
                     query for VECTOR_SEARCH."
                        .into(),
                );
            }
        }
    }
}

fn options_error(options: &str) -> Option<String> {
    if options.is_empty() {
        return Some("options argument of VECTOR_SEARCH cannot be empty.".into());
    }
    let malformed = || format!("Malformated options: {options}");
    let Ok(fields) = crate::encoding::json::object_fields(options) else {
        return Some(malformed());
    };
    let mut brute_force = false;
    let mut fraction = None;
    for (name, value) in fields {
        match name.as_str() {
            "use_brute_force" | "useBruteForce" => match value.as_str() {
                "true" => brute_force = true,
                "false" | "null" => {}
                _ => return Some(malformed()),
            },
            "fraction_lists_to_search" | "fractionListsToSearch" => {
                if value != "null" {
                    let number = value
                        .strip_prefix('"')
                        .and_then(|value| value.strip_suffix('"'))
                        .unwrap_or(&value);
                    let Ok(number) = number.parse::<f64>() else {
                        return Some(malformed());
                    };
                    fraction = Some(number);
                }
            }
            _ => return Some(malformed()),
        }
    }
    if let Some(fraction) = fraction {
        if brute_force {
            return Some(
                "fraction_lists_to_search should not be specified when use_brute_force is set."
                    .into(),
            );
        }
        if fraction <= 0.0 || fraction > 1.0 {
            return Some(format!(
                "fraction_lists_to_search in options of VECTOR_SEARCH should be in the range of \
                 (0, 1]. Got {fraction}."
            ));
        }
    }
    None
}
