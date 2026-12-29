use super::*;
use crate::ascii::NameSet;
use crate::bigquery::field_name::{
    GENERATED_FIELD_PREFIX, illegal_declared_field_name, invalid_query_field_name, name_with_slash,
    published_column_name, published_field_names, reserved_field_name_error, too_long_name_error,
    too_long_nested_name_error,
};
use crate::bigquery::nesting_depth::{path_to_struct, schema_error};
use crate::bigquery::unicode::result_field_characters;
use crate::hash::HashSet;
use crate::types::StructField;

pub(super) fn ddl_field_names(columns: &[r::ColumnDefinition]) -> Result<()> {
    (columns.iter()).try_for_each(empty_struct)?;
    (columns.iter()).try_for_each(illegal_field_name)
}

pub(super) fn empty_struct(column: &r::ColumnDefinition) -> Result<()> {
    reject_if(
        path_to_empty_struct(&column.ty, declared_name)
            .map(|path| format!("Cannot store struct '{}{path}' with no fields", column.name)),
    )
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
    let depth_error = |column: &r::ColumnDefinition| {
        let name = || Cow::Borrowed(&*column.name);
        schema_error(name, &column.ty, declared_name)
    };
    let error = match stmt {
        S::AlterObject(alter) => added_columns(alter).find_map(depth_error),
        _ => declared_columns(stmt)
            .unwrap_or_default()
            .iter()
            .find_map(depth_error),
    };
    reject_value_if(error)
}

pub(super) fn added_columns(
    alter: &r::AlterObjectStmt,
) -> impl Iterator<Item = &r::ColumnDefinition> {
    alter
        .alter_action_list
        .iter()
        .filter_map(|action| match action {
            r::AlterAction::AddColumn(add) => Some(&add.column_definition),
            _ => None,
        })
}

pub(super) fn illegal_field_name(column: &r::ColumnDefinition) -> Result<()> {
    reject_if(illegal_declared_field_name(&column.name))?;
    illegal_nested_field_name(&column.name, &column.ty)
}

fn illegal_nested_field_name(path: &str, ty: &Type) -> Result<()> {
    let fields = match ty {
        Type::Array(element) => return illegal_nested_field_name(path, element),
        Type::Struct(fields) => fields,
        _ => return Ok(()),
    };
    let mut earlier = HashSet::default();
    for (at, field) in fields.iter().enumerate() {
        let Some(name) = field.name.as_deref().filter(|name| !name.is_empty()) else {
            reject!(
                "Illegal field name: field {} of path `{path}` has no name",
                at + 1
            );
        };
        reject_if(illegal_declared_field_name(name))?;
        if !earlier.insert(name) {
            reject!("Duplicate field name = {name}");
        }
        if field.ty.nests_fields() {
            illegal_nested_field_name(&format!("{path}.{name}"), &field.ty)?;
        }
    }
    Ok(())
}

pub(super) fn added_field_repeated_in_another_case(alter: &r::AlterObjectStmt) -> Result<()> {
    added_columns(alter).try_for_each(|column| field_repeated_in_another_case("", &column.ty))
}

pub(super) fn declared_field_repeated_in_another_case(
    columns: &[r::ColumnDefinition],
) -> Result<()> {
    let mut earlier = HashSet::default();
    for column in columns {
        let name = &column.name;
        if !earlier.insert(upper_case(name)) {
            return reject_value(format!("Field {name} already exists in schema"));
        }
        if column.ty.nests_fields() {
            field_repeated_in_another_case(&format!("{name}."), &column.ty)?;
        }
    }
    Ok(())
}

fn upper_case(name: &str) -> String {
    name.chars().flat_map(char::to_uppercase).collect()
}

/// `path` is what precedes the name of a field in its path.
fn field_repeated_in_another_case(path: &str, ty: &Type) -> Result<()> {
    let fields = match ty {
        Type::Array(element) => return field_repeated_in_another_case(path, element),
        Type::Struct(fields) => fields,
        _ => return Ok(()),
    };
    let mut earlier = HashSet::default();
    for field in fields.iter() {
        let name = field_name_of(field);
        if !earlier.insert(upper_case(name)) {
            return reject_value(format!("Field {path}{name} already exists in schema"));
        }
        if field.ty.nests_fields() {
            field_repeated_in_another_case(&format!("{path}{name}."), &field.ty)?;
        }
    }
    Ok(())
}

/// Checks the names of the columns that a query returns and, unless a script computes the value
/// without a query, the depth of their types.
pub(super) fn query_output_schema(stmt: &r::Statement, is_queried: bool) -> Result<()> {
    let Some((columns, is_value_table)) = value_table::result_columns(stmt) else {
        return Ok(());
    };
    let fields = match columns {
        [output] if is_value_table => Some(output.column.ty.struct_fields().unwrap_or_default()),
        _ => None,
    };
    let column = |at: usize| match fields {
        Some(fields) => (field_name_of(&fields[at]), &fields[at].ty),
        None => (&*columns[at].name, &columns[at].column.ty),
    };
    let positions = 0..fields.map_or(columns.len(), <[_]>::len);
    let is_valid = |name: &str| match name {
        "" => !is_value_table,
        _ => name.starts_with('$') && !is_value_table || result_field_characters(name),
    };
    for at in positions.clone() {
        let (name, _) = column(at);
        if !is_valid(name) {
            return reject_value(invalid_query_field_name(name));
        }
    }
    for at in positions.clone() {
        let (name, ty) = column(at);
        if !ty.nests_fields() {
            continue;
        }
        reject_if(path_to_empty_struct(ty, published_name).map(|path| {
            let column = published_column(name, at);
            format!("Unsupported empty struct type for field '{column}{path}'")
        }))?;
    }
    for at in positions {
        let (name, ty) = column(at);
        reject_if(too_long_name_error(name))?;
        if !ty.nests_fields() {
            continue;
        }
        if is_queried {
            let column = || published_column(name, at);
            reject_value_if(schema_error(column, ty, published_name))?;
        }
        reject_if(too_long_nested_name_error(ty))?;
    }
    Ok(())
}

/// The error of a dry run for the first result column or field with a slash in its name.
pub(crate) fn result_name_with_slash(stmt: &r::Statement) -> Result<()> {
    let (columns, _) = value_table::result_columns(stmt).unwrap_or_default();
    let name = (columns.iter()).find_map(|output| name_with_slash(&output.name, &output.column.ty));
    reject_value_if(name.map(invalid_query_field_name))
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
    let mut repeated = Vec::new();
    for name in internal {
        if !seen.insert(name) && listed.insert(name) {
            repeated.push(name);
        }
    }
    if !repeated.is_empty() {
        reject!(
            "Duplicate column names in the result are not supported. Found duplicate(s): {}",
            repeated.join(", ")
        );
    }
    Ok(())
}

/// Refuses published names that are equal in upper case, with which BigQuery fails.
pub(super) fn published_names_repeating_in_another_case(stmt: &r::Statement) -> Result<()> {
    let r::Statement::Query(query) = stmt else {
        return Ok(());
    };
    let columns = &query.output_columns;
    if (columns.iter()).any(|output| may_equal_another(&output.name)) {
        let names: Vec<&str> = columns.iter().map(|output| &*output.name).collect();
        let published = names.iter().enumerate();
        let published = published.map(|(at, name)| published_column_name(name, at));
        // Columns may repeat a name, also in another case.
        names_repeating_in_another_case(&names, &published.collect::<Vec<_>>(), true)?;
    }
    (columns.iter()).try_for_each(|output| published_fields_repeating(&output.column.ty))
}

fn published_fields_repeating(ty: &Type) -> Result<()> {
    let fields = match ty {
        Type::Array(element) => return published_fields_repeating(element),
        Type::Struct(fields) => fields,
        _ => return Ok(()),
    };
    if (fields.iter()).any(|field| may_equal_another(field_name_of(field))) {
        let names: Vec<&str> = fields.iter().map(field_name_of).collect();
        names_repeating_in_another_case(&names, &published_field_names(&names), false)?;
    }
    let mut nested = fields.iter().filter(|field| field.ty.nests_fields());
    nested.try_for_each(|field| published_fields_repeating(&field.ty))
}

/// Whether `name` may be published under another name or equal another one only in upper case.
fn may_equal_another(name: &str) -> bool {
    let start = name.get(..GENERATED_FIELD_PREFIX.len());
    !name.is_ascii() || start.is_some_and(|start| start.eq_ignore_case(GENERATED_FIELD_PREFIX))
}

fn names_repeating_in_another_case(
    names: &[&str],
    published: &[Cow<'_, str>],
    may_equal_in_lower_case: bool,
) -> Result<()> {
    let lower = |at: usize| names[at].chars().flat_map(char::to_lowercase);
    let mut earlier = HashSet::default();
    for (at, name) in published.iter().enumerate() {
        let upper = upper_case(name);
        if name.starts_with('$') || !earlier.contains(&upper) {
            earlier.insert(upper);
            continue;
        }
        let first = published.iter().position(|it| upper_case(it) == upper);
        let first = first.expect("an earlier name is the same in upper case");
        if !may_equal_in_lower_case || !lower(first).eq(lower(at)) {
            return Err(Error::unsupported(format!(
                "a query result whose published names `{}` and `{name}` repeat each other in \
                 another case, which BigQuery answers with an internal error",
                published[first]
            )));
        }
    }
    Ok(())
}

pub(super) fn field_name_of(field: &StructField) -> &str {
    field.name.as_deref().unwrap_or_default()
}

/// The rules that BigQuery applies to one field after the other, a column before the fields in it.
pub(super) fn declared_columns_in_order(
    columns: &[r::ColumnDefinition],
    created: Option<Created<'_>>,
    values: &mut OptionValueChecker<'_>,
) -> Result<()> {
    let created = created.filter(|created| created.table.is_some());
    for column in columns {
        for (at, field) in declared_fields(column).enumerate() {
            reject_value_if(reserved_field_name_error(field.name))?;
            if let Some(created) = created {
                rounding_mode::rounding_mode_outside_numeric(created, &field, values)?;
            }
            let is_the_column = at == 0;
            if is_the_column {
                column_default::declared_column_default(column, values)?;
            }
            embedding_column::embedding_column(column, &field, values)?;
        }
    }
    Ok(())
}
