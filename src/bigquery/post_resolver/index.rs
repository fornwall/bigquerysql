use super::partition_by::partition_by;
use super::*;
use crate::bigquery::index_columns::{
    NO_COLUMN_TO_INDEX, holds_a_type_to_index, holds_a_vector, refused_column,
};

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
    values.check_plain_options(&create.option_list, OptionTarget::VectorIndex)?;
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
    if let Some(option) = named_option(&create.option_list, "index_type")
        && let Some(r::Value::String(ty)) = values
            .value(option, &OptionTarget::VectorIndex.into())?
            .as_deref()
        && ty.eq_ignore_case("IVF")
    {
        reject!("Partition by clause is not supported for IVF index type.");
    }
    let [entry] = &entries[..] else {
        reject!("Only one partition by expression is supported when creating vector index.");
    };
    let Some((column, by)) = partition_by(entry, |_, _| true) else {
        reject!("Invalid Partition By expression");
    };
    let Some(partitioning) = &create.table_scan.table.partitioning else {
        reject!("The base table and vector index must have the same partitioning configuration.");
    };
    if by.is(&column.name, partitioning, values)? == Some(false) {
        reject!(
            "The partitioning spec in create vector index ddl should be the same as the \
             partitioning spec in the base table."
        );
    }
    Ok(())
}

/// The `data_types` that `options` give, or `None` if the catalog does not evaluate them.
fn search_index_options(
    options: &[r::ResolvedOption],
    target: OptionTarget,
    values: &mut OptionValueChecker<'_>,
) -> Result<Option<Vec<Type>>> {
    let mut types = Some(Vec::new());
    values.check_options(options, &target.into(), &mut |name, value| {
        match (name, value.as_deref()) {
            ("data_types", None) => types = None,
            ("data_types", Some(r::Value::Array(names))) => types = Some(indexed_types(names)?),
            _ => {}
        }
        Ok(())
    })?;
    Ok(types)
}

fn indexed_types(names: &[r::Value]) -> Result<Vec<Type>> {
    // BigQuery calls the list of a column the same.
    let list = OptionTarget::SearchIndex.list_name();
    let mut types = Vec::with_capacity(names.len());
    let mut seen = crate::ascii::NameSet::default();
    let mut unsupported = None;
    for name in names {
        let r::Value::String(name) = name else {
            continue;
        };
        if !seen.insert(name) {
            reject!("'data_types' contains duplicates; failed to set 'data_types' in {list}.");
        }
        match indexed_type(name) {
            Ok(ty) => types.push(ty),
            Err(problem) => unsupported = unsupported.or(Some(problem)),
        }
    }
    reject_if(
        unsupported.map(|problem| format!("{problem}; failed to set 'data_types' in {list}.")),
    )?;
    Ok(types)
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
        if own.is_empty() && types.is_none() {
            continue;
        }
        let types = types.as_deref().unwrap_or_default();
        reject_if(refused_column(&column.name, &column.ty, &own, types))?;
    }
    let mut columns = create.table_scan.table.columns.iter();
    if let Some(types) = types
        && create.index_all_columns
        && create.index_item_list.is_empty()
        && !columns.any(|column| holds_a_type_to_index(&column.ty, &types))
    {
        reject!("{NO_COLUMN_TO_INDEX}");
    }
    Ok(())
}
