use super::*;
use std::collections::{HashMap, HashSet};

use crate::ascii::NameSet;
use crate::bigquery::field_name::{
    GENERATED_FIELD_PREFIX, UpperCaseless, illegal_declared_field_name, invalid_query_field_name,
    name_with_slash, published_column_name, published_field_names, reserved_column_name_error,
    too_long_name_error,
};
use crate::bigquery::nesting_depth::{path_to_struct, schema_error};
use crate::bigquery::unicode::result_field_characters;
use crate::types::StructField;

pub(super) fn ddl_field_names(columns: &[r::ColumnDefinition]) -> Result<()> {
    let first = |error: fn(&str, &Type) -> Option<String>| {
        (columns.iter()).find_map(|column| error(&column.name, &column.ty))
    };
    reject_if(first(empty_struct_error).or_else(|| first(field_name_error)))
}

pub(super) fn declared_field_error(column: &str, ty: &Type) -> Option<String> {
    empty_struct_error(column, ty).or_else(|| field_name_error(column, ty))
}

fn empty_struct_error(column: &str, ty: &Type) -> Option<String> {
    let path = path_to_empty_struct(ty, declared_name)?;
    Some(format!(
        "Cannot store struct '{column}{path}' with no fields"
    ))
}

/// The path from a column of type `ty` to its first STRUCT without fields.
fn path_to_empty_struct(ty: &Type, name: fn(&[StructField], usize) -> String) -> Option<String> {
    path_to_struct(ty, 1, |_, fields| fields.is_empty(), name)
}

fn declared_name(fields: &[StructField], at: usize) -> String {
    field_name_of(&fields[at]).into()
}

/// The name of a field in the schema of a result.
fn published_name(fields: &[StructField], at: usize) -> String {
    let names: Vec<&str> = fields.iter().map(field_name_of).collect();
    published_field_names(&names).swap_remove(at).into_owned()
}

/// Checks the depth of the columns that a statement gives a table or a view.
pub(super) fn declared_depth(stmt: &r::Statement) -> Result<()> {
    let columns = match stmt {
        S::AlterObject(alter) => {
            let actions = alter.alter_action_list.iter();
            let added = actions.filter_map(|action| match action {
                r::AlterAction::AddColumn(add) => Some(&add.column_definition),
                _ => None,
            });
            added.collect()
        }
        _ => Vec::from_iter(declared_columns(stmt).unwrap_or_default()),
    };
    let error = columns.iter().find_map(|column| {
        let name = || Cow::Borrowed(&*column.name);
        schema_error(name, &column.ty, declared_name)
    });
    reject_value_if(error)
}

fn field_name_error(column: &str, ty: &Type) -> Option<String> {
    illegal_declared_field_name(column).or_else(|| nested_field_error(column, ty))
}

fn nested_field_error(path: &str, ty: &Type) -> Option<String> {
    let fields = match ty {
        Type::Array(element) => return nested_field_error(path, element),
        Type::Struct(fields) => fields,
        _ => return None,
    };
    let mut earlier = HashSet::with_capacity(fields.len());
    for (at, field) in fields.iter().enumerate() {
        let Some(name) = field.name.as_deref().filter(|name| !name.is_empty()) else {
            return Some(format!(
                "Illegal field name: field {} of path `{path}` has no name",
                at + 1
            ));
        };
        if let Some(message) = illegal_declared_field_name(name) {
            return Some(message);
        }
        if !earlier.insert(name) {
            return Some(format!("Duplicate field name = {name}"));
        }
        if field.ty.nests_fields()
            && let Some(message) = nested_field_error(&format!("{path}.{name}"), &field.ty)
        {
            return Some(message);
        }
    }
    None
}

pub(super) fn field_repeated_in_another_case(stmt: &r::Statement) -> Result<()> {
    if let r::Statement::AlterObject(alter) = stmt {
        let mut actions = alter.alter_action_list.iter();
        return reject_value_if(actions.find_map(|action| match action {
            r::AlterAction::AddColumn(add) => repeated_field_error(None, &add.column_definition.ty),
            _ => None,
        }));
    }
    declared_field_repeated_in_another_case(declared_columns(stmt).unwrap_or_default())
}

pub(super) fn declared_field_repeated_in_another_case(
    columns: &[r::ColumnDefinition],
) -> Result<()> {
    let mut earlier = HashSet::with_capacity(columns.len());
    for column in columns {
        if !earlier.insert(UpperCaseless(&column.name)) {
            return reject_value(already_exists(&column.name));
        }
        reject_value_if(repeated_field_error(Some(&column.name), &column.ty))?;
    }
    Ok(())
}

fn repeated_field_error(parent: Option<&str>, ty: &Type) -> Option<String> {
    let fields = match ty {
        Type::Array(element) => return repeated_field_error(parent, element),
        Type::Struct(fields) => fields,
        _ => return None,
    };
    let mut earlier = HashSet::with_capacity(fields.len());
    for field in fields.iter() {
        let name = field_name_of(field);
        let path = || match parent {
            Some(parent) => format!("{parent}.{name}"),
            None => name.to_string(),
        };
        if !earlier.insert(UpperCaseless(name)) {
            return Some(already_exists(&path()));
        }
        if field.ty.nests_fields()
            && let Some(message) = repeated_field_error(Some(&path()), &field.ty)
        {
            return Some(message);
        }
    }
    None
}

fn already_exists(path: &str) -> String {
    format!("Field {path} already exists in schema")
}

/// Checks the names of the columns that a query returns and, unless a script computes the value
/// without a query, the depth of their types.
pub(super) fn query_output_schema(stmt: &r::Statement, is_queried: bool) -> Result<()> {
    let Some((columns, is_value_table)) = value_table::result_columns(stmt) else {
        return Ok(());
    };
    match columns {
        [output] if is_value_table => match &output.column.ty {
            Type::Struct(fields) => {
                let names = fields.iter().map(|field| (field_name_of(field), &field.ty));
                output_schema(names, is_queried, |name| {
                    !name.is_empty() && result_field_characters(name)
                })
            }
            _ => Ok(()),
        },
        _ => {
            let names = (columns.iter()).map(|output| (&*output.name, &output.column.ty));
            output_schema(names, is_queried, |name| {
                name.starts_with('$') || result_field_characters(name)
            })
        }
    }
}

/// The error of a dry run for the first result column or field with a slash in its name.
pub(crate) fn result_name_with_slash(stmt: &r::Statement) -> Result<()> {
    let (columns, _) = value_table::result_columns(stmt).unwrap_or_default();
    let name = (columns.iter()).find_map(|output| name_with_slash(&output.name, &output.column.ty));
    reject_value_if(name.map(invalid_query_field_name))
}

fn output_schema<'a>(
    names: impl Iterator<Item = (&'a str, &'a Type)> + Clone,
    is_queried: bool,
    is_valid: fn(&str) -> bool,
) -> Result<()> {
    if let Some((name, _)) = names.clone().find(|(name, _)| !is_valid(name)) {
        return reject_value(invalid_query_field_name(name));
    }
    let empty = names.clone().enumerate().find_map(|(at, (name, ty))| {
        let path = path_to_empty_struct(ty, published_name)?;
        let column = published_column(name, at);
        Some(format!(
            "Unsupported empty struct type for field '{column}{path}'"
        ))
    });
    reject_if(empty)?;
    for (at, (name, ty)) in names.enumerate() {
        reject_if(too_long_name_error(name, &Type::Int64))?;
        if is_queried {
            let column = || published_column(name, at);
            reject_value_if(schema_error(column, ty, published_name))?;
        }
        reject_if(too_long_name_error("", ty))?;
    }
    Ok(())
}

fn published_column(name: &str, at: usize) -> Cow<'_, str> {
    if name.starts_with('$') {
        Cow::Owned(format!("f{at}_"))
    } else {
        published_column_name(name, at)
    }
}

/// Rejects a query that returns two columns under the same internal name, such as `$col1`. Columns
/// with a name of their own may repeat it.
pub(super) fn repeated_internal_names(stmt: &r::Statement) -> Result<()> {
    let r::Statement::Query(query) = stmt else {
        return Ok(());
    };
    let names = query.output_columns.iter().map(|output| &*output.name);
    let internal = names.filter(|name| name.starts_with('$'));
    if internal.clone().nth(1).is_none() {
        return Ok(());
    }
    let (mut seen, mut listed) = (NameSet::default(), NameSet::default());
    let repeated: Vec<_> = internal
        .filter(|name| !seen.insert(name) && listed.insert(name))
        .collect();
    if !repeated.is_empty() {
        reject!(
            "Duplicate column names in the result are not supported. Found duplicate(s): {}",
            repeated.join(", ")
        );
    }
    Ok(())
}

pub(super) fn published_names_repeating_in_another_case(stmt: &r::Statement) -> Result<()> {
    let r::Statement::Query(query) = stmt else {
        return Ok(());
    };
    let columns = &query.output_columns;
    if query.is_value_table
        && let [output] = &columns[..]
        && let Type::Struct(fields) = &output.column.ty
    {
        return repeated_published_field(fields).map_or(Ok(()), unsupported);
    }
    repeated_published_column(columns)
        .or_else(|| {
            columns
                .iter()
                .find_map(|output| repeated_nested_published_name(&output.column.ty))
        })
        .map_or(Ok(()), unsupported)
}

fn repeated_published_column(columns: &[r::OutputColumn]) -> Option<String> {
    let could_repeat = columns
        .iter()
        .any(|output| !output.name.is_ascii() || output.name.starts_with(GENERATED_FIELD_PREFIX));
    if !could_repeat {
        return None;
    }
    let published: Vec<(&str, Cow<'_, str>)> = columns
        .iter()
        .enumerate()
        .filter(|(_, output)| !output.name.is_empty() && !output.name.starts_with('$'))
        .map(|(at, output)| (&*output.name, published_column_name(&output.name, at)))
        .collect();
    let mut first: HashMap<UpperCaseless<'_>, usize> = HashMap::with_capacity(published.len());
    for (at, (declared, name)) in published.iter().enumerate() {
        let earlier = *first.entry(UpperCaseless(name)).or_insert(at);
        let (earlier_declared, earlier_name) = &published[earlier];
        if !lower_case_equal(earlier_declared, declared) {
            return Some(repeated_published_name(earlier_name, name));
        }
    }
    None
}

fn lower_case_equal(left: &str, right: &str) -> bool {
    left.chars()
        .flat_map(char::to_lowercase)
        .eq(right.chars().flat_map(char::to_lowercase))
}

pub(super) fn field_name_of(field: &crate::types::StructField) -> &str {
    field.name.as_deref().unwrap_or_default()
}

fn repeated_published_field(fields: &[crate::types::StructField]) -> Option<String> {
    let could_repeat = fields.iter().map(field_name_of).any(|name| {
        !name.is_ascii()
            || name
                .get(..GENERATED_FIELD_PREFIX.len())
                .is_some_and(|head| head.eq_ignore_case(GENERATED_FIELD_PREFIX))
    });
    if could_repeat {
        let names: Vec<&str> = fields.iter().map(field_name_of).collect();
        let published = published_field_names(&names);
        let mut earlier = HashSet::with_capacity(published.len());
        for name in &published {
            if let Some(UpperCaseless(first)) = earlier.get(&UpperCaseless(name)) {
                return Some(repeated_published_name(first, name));
            }
            earlier.insert(UpperCaseless(name));
        }
    }
    fields
        .iter()
        .find_map(|field| repeated_nested_published_name(&field.ty))
}

fn repeated_nested_published_name(ty: &Type) -> Option<String> {
    match ty {
        Type::Array(element) => repeated_nested_published_name(element),
        Type::Struct(fields) => repeated_published_field(fields),
        _ => None,
    }
}

fn repeated_published_name(earlier: &str, later: &str) -> String {
    format!(
        "a query result whose published names `{earlier}` and `{later}` repeat each other in \
         another case, which BigQuery answers with an internal error"
    )
}

fn unsupported(message: String) -> Result<()> {
    Err(Error::unsupported(message))
}

/// The rules that BigQuery applies to one column after the other.
pub(super) fn declared_columns_in_order(
    columns: &[r::ColumnDefinition],
    created: Option<Created<'_>>,
    values: &mut OptionValueChecker<'_>,
) -> Result<()> {
    let created = created.filter(|created| created.table.is_some());
    for column in columns {
        reject_value_if(reserved_column_name_error(&column.name, &column.ty))?;
        column_default::declared_column_default(column)?;
        for field in declared_fields(column) {
            if let Some(created) = created {
                rounding_mode::rounding_mode_outside_numeric(created, &field, values)?;
            }
            embedding_column::embedding_column(column, &field, values)?;
        }
    }
    Ok(())
}
