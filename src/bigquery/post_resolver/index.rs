use super::option_values::{OptionValueChecker, OptionsClause, check_options, constant_options};
use super::partition_by::partition_by;
use super::*;
use crate::bigquery::ddl_option::OptionTarget;
use crate::bigquery::table_schema::schema_type_name;

/// The rules of the columns and the options of a created index.
pub(super) fn created_index(
    create: &r::CreateIndexStmt,
    values: &mut OptionValueChecker<'_>,
) -> Result<()> {
    let items = &create.index_item_list;
    if create.index_type == r::IndexType::Search {
        let mut own_types = Vec::with_capacity(items.len());
        for item in items {
            let target = OptionTarget::SearchIndexColumn;
            own_types.push(search_index_options(&item.option_list, target, values)?);
        }
        let target = OptionTarget::SearchIndex;
        let types = search_index_options(&create.option_list, target, values)?;
        return search_index_columns(create, own_types, types);
    }
    if create.index_type == r::IndexType::Ai {
        return ai_index(create);
    }
    if !(items.iter()).all(|item| holds_a_vector(item.column_ref.ty())) {
        reject!(
            "The vector index field must be either the generated embedding column or the array of \
             double when creating a vector index"
        );
    }
    constant_options(&create.option_list, OptionTarget::VectorIndex)?;
    vector_index_partitioning(create, values)?;
    let mut stored = create.storing_expression_list.iter();
    if !stored.all(|stored| matches!(stored, r::Expr::ColumnRef { .. })) {
        reject!("Storing expression supports top level column names only.");
    }
    Ok(())
}

fn ai_index(create: &r::CreateIndexStmt) -> Result<()> {
    if !create.option_list.is_empty() {
        reject!("OPTIONS clause is not supported for AI INDEX.");
    }
    let mut columns = create.table_scan.table.columns.iter();
    if create.index_auto_columns && !columns.any(|column| column.ty == Type::String) {
        reject!(
            "Table {} does not contain any string columns supported by AI INDEX.",
            create.table_name_path.join(".")
        );
    }
    for item in &create.index_item_list {
        if let r::Expr::ColumnRef { column, .. } = &item.column_ref
            && column.ty != Type::String
        {
            reject!(
                "Column {} of type {} is not supported by AI INDEX.",
                column.name,
                column.ty
            );
        }
    }
    Ok(())
}

fn vector_index_partitioning(
    create: &r::CreateIndexStmt,
    values: &mut OptionValueChecker<'_>,
) -> Result<()> {
    let entries = &create.partition_by_list;
    if entries.is_empty() {
        return Ok(());
    }
    let mut options = create.option_list.iter();
    let index_type = options.find(|option| option.name.eq_ignore_case("index_type"));
    let index_type = match index_type {
        Some(option) => values.value(option, &OptionTarget::VectorIndex.into())?,
        None => None,
    };
    match index_type.as_deref() {
        Some(r::Value::String(ty)) if ty.eq_ignore_case("IVF") => Err(invalid!(
            "Partition by clause is not supported for IVF index type."
        )),
        Some(_) if entries.len() > 1 => Err(invalid!(
            "Only one partition by expression is supported when creating vector index."
        )),
        Some(_) if partition_by(&entries[0], |_, _| true).is_none() => {
            Err(invalid!("Invalid Partition By expression"))
        }
        Some(_) if create.table_scan.table.partitioning.is_none() => Err(invalid!(
            "The base table and vector index must have the same partitioning configuration."
        )),
        _ => Err(Error::unsupported(
            "a partitioned vector index, which must be partitioned as its table is",
        )),
    }
}

/// Whether the type is that of an embedding, or of the `STRUCT` that a generated one is stored in.
fn holds_a_vector(ty: &Type) -> bool {
    match ty {
        Type::Array(element) => **element == Type::Float64,
        Type::Struct(fields) => fields.iter().any(|field| holds_a_vector(&field.ty)),
        _ => false,
    }
}

/// The `data_types` that `options` give, or `None` if the catalog does not evaluate them.
fn search_index_options(
    options: &[r::ResolvedOption],
    target: OptionTarget,
    values: &mut OptionValueChecker<'_>,
) -> Result<Option<Vec<Type>>> {
    let list = OptionsClause::from(target);
    let mut types = Some(Vec::new());
    check_options(options, &list, |declared, option| {
        let value = values.valid_value(declared, option, &list)?;
        if declared.name == "data_types" {
            match value.as_deref() {
                None => types = None,
                Some(r::Value::Array(names)) => types = Some(indexed_types(names)?),
                Some(_) => {}
            }
        }
        Ok(())
    })?;
    Ok(types)
}

fn indexed_types(names: &[r::Value]) -> Result<Vec<Type>> {
    let mut types = Vec::with_capacity(names.len());
    let mut seen = crate::ascii::NameSet::default();
    let mut repeats = false;
    for name in names {
        let r::Value::String(name) = name else {
            continue;
        };
        types.push(indexed_type(name));
        repeats |= !seen.insert(name);
    }
    let types = if repeats {
        Err("'data_types' contains duplicates".to_owned())
    } else {
        types.into_iter().collect()
    };
    types.map_err(|problem| {
        // BigQuery calls the list of a column the same.
        let list = OptionTarget::SearchIndex.list_name();
        invalid!("{problem}; failed to set 'data_types' in {list}.")
    })
}

/// The type that `name`, one that `data_types` takes, stands for, or why a search index does not
/// take it.
fn indexed_type(name: &str) -> std::result::Result<Type, String> {
    let name = name.to_ascii_uppercase();
    match name.as_str() {
        "STRING" => Ok(Type::String),
        "INT64" => Ok(Type::Int64),
        "TIMESTAMP" => Ok(Type::Timestamp),
        "ARRAY" | "JSON" | "STRUCT" => Err(format!(
            "Data types of subfields for '{name}' columns need to be specified"
        )),
        _ => Err(format!("'{name}' is not supported in search indexes")),
    }
}

/// Checks that each column holds a type that it names itself or, if it names none, one of the
/// index's `types`.
fn search_index_columns(
    create: &r::CreateIndexStmt,
    own_types: Vec<Option<Vec<Type>>>,
    types: Option<Vec<Type>>,
) -> Result<()> {
    let types = types.map(|types| match &types[..] {
        [] => vec![Type::String],
        _ => types,
    });
    for (item, own) in create.index_item_list.iter().zip(own_types) {
        let (r::Expr::ColumnRef { column, .. }, Some(own)) = (&item.column_ref, own) else {
            continue;
        };
        let has_own = !own.is_empty();
        let Some(types) = (if has_own { Some(&own) } else { types.as_ref() }) else {
            continue;
        };
        if holds_a_type(&column.ty, types) {
            continue;
        }
        let types: Vec<_> = types.iter().map(schema_type_name).collect();
        let (name, types) = (&column.name, types.join(", "));
        let ty = column.ty.array_element().unwrap_or(&column.ty);
        reject!(
            "{}",
            match ty {
                _ if has_own => {
                    format!("The column {name} does not contain data types [{types}] to index.")
                }
                Type::Struct(_) => format!(
                    "There is no index field generated for the index configuration node '{name}' \
                     to match with the list of data types to index [{types}]."
                ),
                ty => format!(
                    "The data type of column '{name}' is {} which is not in the list of data \
                     types to index [{types}].",
                    schema_type_name(ty)
                ),
            }
        );
    }
    let mut columns = create.table_scan.table.columns.iter();
    if let Some(types) = types
        && create.index_all_columns
        && create.index_item_list.is_empty()
        && !columns.any(|column| holds_a_type(&column.ty, &types))
    {
        reject!("There is no index fields generated by the given SearchIndexConfiguration.");
    }
    Ok(())
}

/// Whether the type is or nests one of `types`, as any JSON value may.
fn holds_a_type(ty: &Type, types: &[Type]) -> bool {
    match ty {
        Type::Json => true,
        Type::Array(element) => holds_a_type(element, types),
        Type::Struct(fields) => fields.iter().any(|field| holds_a_type(&field.ty, types)),
        ty => types.contains(ty),
    }
}
