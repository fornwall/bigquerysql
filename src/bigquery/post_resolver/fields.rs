use super::*;
use std::collections::{HashMap, HashSet};

use crate::bigquery::field_name::{
    GENERATED_FIELD_PREFIX, UpperCaseless, illegal_declared_field_name, invalid_query_field_name,
    published_column_name, published_field_names, reserved_column_name_error,
};
use crate::bigquery::unicode::valid_flexible_field_name;

pub(super) fn ddl_field_names(stmt: &r::Statement) -> Result<()> {
    let Some(columns) = declared_columns(stmt) else {
        return Ok(());
    };
    reject_if(
        columns
            .iter()
            .find_map(|column| declared_field_error(&column.name, &column.ty)),
    )
}

pub(super) fn declared_field_error(column: &str, ty: &Type) -> Option<String> {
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
        return alter
            .alter_action_list
            .iter()
            .find_map(|action| match action {
                r::AlterAction::AddColumn(add) => {
                    repeated_field_error(None, &add.column_definition.ty)
                }
                _ => None,
            })
            .map_or(Ok(()), reject);
    }
    let Some(columns) = declared_columns(stmt) else {
        return Ok(());
    };
    let mut earlier = HashSet::with_capacity(columns.len());
    for column in columns {
        if !earlier.insert(UpperCaseless(&column.name)) {
            return reject(already_exists(&column.name));
        }
        if let Some(message) = repeated_field_error(Some(&column.name), &column.ty) {
            return reject(message);
        }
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
        let path = match parent {
            Some(parent) => format!("{parent}.{name}"),
            None => name.to_string(),
        };
        if !earlier.insert(UpperCaseless(name)) {
            return Some(already_exists(&path));
        }
        if field.ty.nests_fields()
            && let Some(message) = repeated_field_error(Some(&path), &field.ty)
        {
            return Some(message);
        }
    }
    None
}

fn already_exists(path: &str) -> String {
    format!("Field {path} already exists in schema")
}

pub(super) fn query_output_names(stmt: &r::Statement) -> Result<()> {
    let r::Statement::Query(query) = stmt else {
        return Ok(());
    };
    if query.is_value_table {
        return value_table_field_names(&query.output_columns);
    }
    for output in &query.output_columns {
        if !output.name.starts_with('$') && !valid_flexible_field_name(&output.name) {
            return reject(invalid_query_field_name(&output.name));
        }
    }
    Ok(())
}

fn value_table_field_names(output_columns: &[r::OutputColumn]) -> Result<()> {
    let [output] = output_columns else {
        return Ok(());
    };
    let Type::Struct(fields) = &output.column.ty else {
        return Ok(());
    };
    for field in fields.iter() {
        let name = field_name_of(field);
        if name.is_empty() || !valid_flexible_field_name(name) {
            return reject(invalid_query_field_name(name));
        }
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

fn field_name_of(field: &crate::types::StructField) -> &str {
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

pub(super) fn reserved_field_name_then_column_default(stmt: &r::Statement) -> Result<()> {
    let Some(columns) = declared_columns(stmt) else {
        return column_default::first_altered_column_default(stmt);
    };
    for column in columns {
        reject_if(reserved_column_name_error(&column.name, &column.ty))?;
        column_default::declared_column_default(column)?;
    }
    Ok(())
}
