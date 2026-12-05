use super::*;
use std::collections::{HashMap, HashSet};

use crate::product::field_name::{
    GENERATED_FIELD_PREFIX, UpperCaseless, an_illegal_declared_field_name,
    an_invalid_query_field_name, published_column_name, published_field_names,
    the_first_reserved_field_name,
};
use crate::product::unicode::valid_flexible_field_name;

pub(super) fn ddl_field_names(stmt: &r::Statement) -> Result<()> {
    let Some(columns) = declared_columns(stmt) else {
        return Ok(());
    };
    columns
        .iter()
        .find_map(|column| first_refused_field(&column.name, &column.ty))
        .map_or(Ok(()), refuse)
}

pub(super) fn first_refused_field(column: &str, ty: &Type) -> Option<String> {
    an_illegal_declared_field_name(column).or_else(|| field_refused_below(column, ty))
}

fn field_refused_below(path: &str, ty: &Type) -> Option<String> {
    let fields = match ty {
        Type::Array(element) => return field_refused_below(path, element),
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
        if let Some(refusal) = an_illegal_declared_field_name(name) {
            return Some(refusal);
        }
        if !earlier.insert(name) {
            return Some(format!("Duplicate field name = {name}"));
        }
        if nests_fields(&field.ty)
            && let Some(refusal) = field_refused_below(&format!("{path}.{name}"), &field.ty)
        {
            return Some(refusal);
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
                    field_repeated_below(None, &add.column_definition.ty)
                }
                _ => None,
            })
            .map_or(Ok(()), refuse);
    }
    let Some(columns) = declared_columns(stmt) else {
        return Ok(());
    };
    let mut earlier = HashSet::with_capacity(columns.len());
    for column in columns {
        if !earlier.insert(UpperCaseless(&column.name)) {
            return refuse(already_exists(&column.name));
        }
        if let Some(refusal) = field_repeated_below(Some(&column.name), &column.ty) {
            return refuse(refusal);
        }
    }
    Ok(())
}

fn field_repeated_below(parent: Option<&str>, ty: &Type) -> Option<String> {
    let fields = match ty {
        Type::Array(element) => return field_repeated_below(parent, element),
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
        if nests_fields(&field.ty)
            && let Some(refusal) = field_repeated_below(Some(&path), &field.ty)
        {
            return Some(refusal);
        }
    }
    None
}

fn already_exists(path: &str) -> String {
    format!("Field {path} already exists in schema")
}

fn nests_fields(ty: &Type) -> bool {
    match ty {
        Type::Struct(_) => true,
        Type::Array(element) => nests_fields(element),
        _ => false,
    }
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
            return refuse(an_invalid_query_field_name(&output.name));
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
            return refuse(an_invalid_query_field_name(name));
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
        return published_field_repeated(fields).map_or(Ok(()), unanswerable);
    }
    published_column_repeated(columns)
        .or_else(|| {
            columns
                .iter()
                .find_map(|output| published_field_repeated_below(&output.column.ty))
        })
        .map_or(Ok(()), unanswerable)
}

fn published_column_repeated(columns: &[r::OutputColumn]) -> Option<String> {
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
    for (at, (written, name)) in published.iter().enumerate() {
        let held = *first.entry(UpperCaseless(name)).or_insert(at);
        let (held_written, held_name) = &published[held];
        if !lower_case_equal(held_written, written) {
            return Some(renamed_into_a_repeat(held_name, name));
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

fn published_field_repeated(fields: &[crate::types::StructField]) -> Option<String> {
    let could_repeat = fields.iter().map(field_name_of).any(|name| {
        !name.is_ascii()
            || name
                .get(..GENERATED_FIELD_PREFIX.len())
                .is_some_and(|head| head.eq_ignore_ascii_case(GENERATED_FIELD_PREFIX))
    });
    if could_repeat {
        let names: Vec<&str> = fields.iter().map(field_name_of).collect();
        let published = published_field_names(&names);
        let mut earlier = HashSet::with_capacity(published.len());
        for name in &published {
            if let Some(UpperCaseless(held)) = earlier.get(&UpperCaseless(name)) {
                return Some(renamed_into_a_repeat(held, name));
            }
            earlier.insert(UpperCaseless(name));
        }
    }
    fields
        .iter()
        .find_map(|field| published_field_repeated_below(&field.ty))
}

fn published_field_repeated_below(ty: &Type) -> Option<String> {
    match ty {
        Type::Array(element) => published_field_repeated_below(element),
        Type::Struct(fields) => published_field_repeated(fields),
        _ => None,
    }
}

fn renamed_into_a_repeat(earlier: &str, later: &str) -> String {
    format!(
        "a query result whose published names `{earlier}` and `{later}` repeat each other in \
         another case, which BigQuery answers with an internal error"
    )
}

fn unanswerable(refusal: String) -> Result<()> {
    Err(Error::unsupported(refusal))
}

pub(super) fn reserved_field_name_then_column_default(stmt: &r::Statement) -> Result<()> {
    let Some(columns) = declared_columns(stmt) else {
        return column_default::first_altered_column_default(stmt);
    };
    for column in columns {
        the_first_reserved_field_name(&column.name, &column.ty).map_or(Ok(()), refuse)?;
        column_default::declared_column_default(column)?;
    }
    Ok(())
}
