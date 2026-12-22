use super::option_values::{OptionValueChecker, OptionsClause, check_options};
use super::*;
use crate::bigquery::ddl_option::OptionTarget;
use crate::bigquery::option_setting::invalid_option_value;
use crate::bigquery::table_schema::schema_type_name;

const LIST: &str = OptionTarget::SearchIndex.list_name();
const ANALYZERS: [&str; 3] = ["LOG_ANALYZER", "NO_OP_ANALYZER", "PATTERN_ANALYZER"];
const INDEXED_TYPES: [(&str, Type); 3] = [
    ("STRING", Type::String),
    ("INT64", Type::Int64),
    ("TIMESTAMP", Type::Timestamp),
];
const NESTING_TYPES: [&str; 3] = ["ARRAY", "JSON", "STRUCT"];
const OTHER_TYPES: [&str; 11] = [
    "BIGNUMERIC",
    "BOOL",
    "BYTES",
    "DATE",
    "DATETIME",
    "FLOAT64",
    "GEOGRAPHY",
    "INTERVAL",
    "NUMERIC",
    "RANGE",
    "TIME",
];

/// The rules of the columns and the options of a search or vector index.
pub(super) fn created_index(
    create: &r::CreateIndexStmt,
    values: &mut OptionValueChecker<'_>,
) -> Result<()> {
    if create.index_type == r::IndexType::Search {
        let types = search_index_options(&create.option_list, values)?;
        return types.map_or(Ok(()), |types| search_index_columns(create, &types));
    }
    if indexed_columns(create).any(|column| !holds_a_vector(&column.ty)) {
        return reject(
            "The vector index field must be either the generated embedding column or the array of \
             double when creating a vector index",
        );
    }
    let list = OptionTarget::VectorIndex.into();
    check_options(&create.option_list, &list, |_| Ok(()))
}

fn indexed_columns(create: &r::CreateIndexStmt) -> impl Iterator<Item = &r::ResolvedColumn> {
    let items = create.index_item_list.iter();
    items.filter_map(|item| match &item.column_ref {
        r::Expr::ColumnRef { column, .. } => Some(column),
        _ => None,
    })
}

/// Whether the type is that of an embedding, or of the `STRUCT` that a generated one is stored in.
fn holds_a_vector(ty: &Type) -> bool {
    match ty {
        Type::Array(element) => **element == Type::Float64,
        Type::Struct(fields) => fields.iter().any(|field| holds_a_vector(&field.ty)),
        _ => false,
    }
}

/// The types that the index covers, or `None` if the catalog does not evaluate them.
fn search_index_options(
    options: &[r::ResolvedOption],
    values: &mut OptionValueChecker<'_>,
) -> Result<Option<Vec<Type>>> {
    let list = OptionsClause::from(OptionTarget::SearchIndex);
    let mut types = Some(Vec::new());
    check_options(options, &list, |option| {
        let is_types = option.name.eq_ignore_case("data_types");
        match values.value(option, &list)?.as_deref() {
            None if is_types => types = None,
            Some(r::Value::Array(names)) if is_types => types = Some(indexed_types(names)?),
            Some(r::Value::String(written))
                if option.name.eq_ignore_case("analyzer")
                    && !ANALYZERS.iter().any(|name| written.eq_ignore_case(name)) =>
            {
                return reject(invalid_option_value(written, "analyzer", LIST));
            }
            _ => {}
        }
        Ok(())
    })?;
    if types.as_ref().is_some_and(Vec::is_empty) {
        types = Some(vec![Type::String]);
    }
    Ok(types)
}

fn indexed_types(names: &[r::Value]) -> Result<Vec<Type>> {
    let names = names.iter().filter_map(|name| match name {
        r::Value::String(name) => Some(name.as_str()),
        _ => None,
    });
    let is_in = |types: &[&str], name: &str| types.iter().any(|ty| ty.eq_ignore_case(name));
    let indexed = |name: &str| {
        let mut types = INDEXED_TYPES.into_iter();
        types.find_map(|(ty, indexed)| ty.eq_ignore_case(name).then_some(indexed))
    };
    for name in names.clone() {
        if indexed(name).is_none() && !is_in(&NESTING_TYPES, name) && !is_in(&OTHER_TYPES, name) {
            return reject(invalid_option_value(name, "data_types", LIST));
        }
    }
    let mut seen = crate::ascii::NameSet::default();
    let problem = if !names.clone().all(|name| seen.insert(name)) {
        "'data_types' contains duplicates".to_string()
    } else if let Some(name) = names.clone().find(|name| indexed(name).is_none()) {
        let name = name.to_ascii_uppercase();
        if is_in(&NESTING_TYPES, &name) {
            format!("Data types of subfields for '{name}' columns need to be specified")
        } else {
            format!("'{name}' is not supported in search indexes")
        }
    } else {
        return Ok(names.filter_map(indexed).collect());
    };
    reject(format!("{problem}; failed to set 'data_types' in {LIST}."))
}

fn search_index_columns(create: &r::CreateIndexStmt, types: &[Type]) -> Result<()> {
    if create.index_all_columns {
        let mut columns = create.table_scan.table.columns().iter();
        if columns.any(|column| holds_a_type(&column.ty, types)) {
            return Ok(());
        }
        return reject("There is no index fields generated by the given SearchIndexConfiguration.");
    }
    let Some(column) = indexed_columns(create).find(|column| !holds_a_type(&column.ty, types))
    else {
        return Ok(());
    };
    let types: Vec<_> = types.iter().map(schema_type_name).collect();
    let types = types.join(", ");
    let name = &column.name;
    let ty = match &column.ty {
        Type::Array(element) => element,
        ty => ty,
    };
    reject(match ty {
        Type::Struct(_) => format!(
            "There is no index field generated for the index configuration node '{name}' to match \
             with the list of data types to index [{types}]."
        ),
        ty => format!(
            "The data type of column '{name}' is {} which is not in the list of data types to \
             index [{types}].",
            schema_type_name(ty)
        ),
    })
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
