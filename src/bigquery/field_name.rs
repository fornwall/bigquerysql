use crate::ascii::EqIgnoreCase as _;
use std::borrow::Cow;
use std::collections::HashSet;
use std::hash::{Hash, Hasher};

use crate::ascii::CaseInsensitiveName;
use crate::bigquery::unicode::{
    flexible_field_characters, result_field_characters, valid_declared_field_name,
};
use crate::types::Type;

pub(crate) const GENERATED_FIELD_PREFIX: &str = "_field_";

/// The prefixes of the names BigQuery keeps for its own columns, with its errors' list of them.
const RESERVED_PREFIXES: [(&[&str], &str); 2] = [
    (
        &[
            "_PARTITION",
            "_TABLE_",
            "_FILE_",
            "_ROW_TIMESTAMP",
            "__ROOT__",
            "_COLIDENTIFIER",
            "__DREMEL_PK_MERGED_STRUCT_",
        ],
        "_PARTITION, _TABLE_, _FILE_, _ROW_TIMESTAMP, __ROOT__, _COLIDENTIFIER, and \
         __DREMEL_PK_MERGED_STRUCT_",
    ),
    (
        &[
            "_CHANGE_TYPE",
            "_CHANGE_TIMESTAMP",
            "_ADJUSTED_CHANGE_TIMESTAMP",
            "_CHANGE_SEQUENCE_NUMBER",
        ],
        "_CHANGE_TYPE, _CHANGE_TIMESTAMP, _ADJUSTED_CHANGE_TIMESTAMP and \
         _CHANGE_SEQUENCE_NUMBER",
    ),
];

/// The error BigQuery reports for a column or field named with a reserved prefix,
/// such as `_PARTITION` or `_CHANGE_TYPE`, compared case-insensitively; `None` for
/// an allowed name.
pub fn reserved_field_name_error(name: &str) -> Option<String> {
    let (_, listed) = RESERVED_PREFIXES.iter().find(|(prefixes, _)| {
        prefixes.iter().any(|prefix| {
            name.get(..prefix.len())
                .is_some_and(|start| start.eq_ignore_case(prefix))
        })
    })?;
    Some(format!(
        "Invalid field name \"{name}\". Field names are not allowed to start with the \
         (case-insensitive) prefixes {listed}"
    ))
}

/// Like [`reserved_field_name_error`], but also checks the field names nested in `ty`'s
/// structs and arrays, reporting the first reserved one.
pub fn reserved_column_name_error(name: &str, ty: &Type) -> Option<String> {
    reserved_field_name_error(name).or_else(|| first_reserved_nested_field_name(ty))
}

fn first_reserved_nested_field_name(ty: &Type) -> Option<String> {
    match ty {
        Type::Array(element) => first_reserved_nested_field_name(element),
        Type::Struct(fields) => fields.iter().find_map(|field| match &field.name {
            Some(name) => reserved_column_name_error(name, &field.ty),
            None => first_reserved_nested_field_name(&field.ty),
        }),
        _ => None,
    }
}

pub(crate) struct UpperCaseless<'a>(pub(crate) &'a str);

impl Hash for UpperCaseless<'_> {
    fn hash<H: Hasher>(&self, state: &mut H) {
        for ch in self.0.chars().flat_map(char::to_uppercase) {
            state.write_u32(u32::from(ch));
        }
    }
}

impl PartialEq for UpperCaseless<'_> {
    fn eq(&self, other: &Self) -> bool {
        self.0
            .chars()
            .flat_map(char::to_uppercase)
            .eq(other.0.chars().flat_map(char::to_uppercase))
    }
}

impl Eq for UpperCaseless<'_> {}

/// The field names BigQuery reports in a result schema for struct fields named
/// `names`: a repeated (case-insensitively), empty, `_field_`-prefixed or otherwise
/// unpublishable name becomes `_field_N`, where `N` is its 1-based position.
pub fn published_field_names<'a>(names: &[&'a str]) -> Vec<Cow<'a, str>> {
    let mut earlier = HashSet::with_capacity(names.len());
    names
        .iter()
        .enumerate()
        .map(|(at, &name)| {
            let repeated = !earlier.insert(CaseInsensitiveName(name));
            let generated = repeated
                || name.is_empty()
                || has_generated_prefix(name)
                || !result_field_characters(name);
            if generated {
                Cow::Owned(generated_field_name(at))
            } else {
                Cow::Borrowed(name)
            }
        })
        .collect()
}

/// The first name with a slash in the column `name` of type `ty` that a query returns, if BigQuery
/// does not replace that name by a generated one. A query that runs returns the column or field
/// under this name; a dry run refuses it.
pub fn name_with_slash<'a>(name: &'a str, ty: &'a Type) -> Option<&'a str> {
    if name.contains('/') && result_field_characters(name) {
        return Some(name);
    }
    match ty {
        Type::Array(element) => name_with_slash("", element),
        Type::Struct(fields) => (fields.iter()).find_map(|field| {
            name_with_slash(field.name.as_deref().unwrap_or_default(), &field.ty)
        }),
        _ => None,
    }
}

/// The name BigQuery reports in a result schema for the column at 0-based position
/// `at`: a name starting with `_field_` becomes `_field_N`, where `N` is `at + 1`, unless it holds
/// a slash.
pub fn published_column_name(name: &str, at: usize) -> Cow<'_, str> {
    if has_generated_prefix(name) {
        Cow::Owned(generated_field_name(at))
    } else {
        Cow::Borrowed(name)
    }
}

/// Whether BigQuery replaces `name` because it starts like a generated one: not if it holds a
/// slash, as those that it generates never do.
fn has_generated_prefix(name: &str) -> bool {
    name.starts_with(GENERATED_FIELD_PREFIX) && !name.contains('/')
}

fn generated_field_name(at: usize) -> String {
    format!("{GENERATED_FIELD_PREFIX}{}", at + 1)
}

pub(crate) fn illegal_declared_field_name(name: &str) -> Option<String> {
    (!valid_declared_field_name(name)).then(|| format!("Illegal field name: {name}"))
}

pub(crate) fn invalid_query_field_name(name: &str) -> String {
    format!(
        "Invalid field name \"{name}\". Fields must contain the allowed characters, and be at \
         most 300 characters long. For allowed characters, please refer to \
         https://cloud.google.com/bigquery/docs/schemas#column_names"
    )
}

pub(crate) fn strictly_invalid_field_name(name: &str) -> String {
    format!(
        "Invalid field name \"{name}\". Fields must contain only letters, numbers, and \
         underscores, start with a letter or underscore, and be at most 300 characters long."
    )
}

pub(crate) fn too_long_name_error(name: &str) -> Option<String> {
    (name.len() > 300 && name.chars().count() > 300).then(|| strictly_invalid_field_name(name))
}

/// The first published field name in `ty` that is too long.
pub(crate) fn too_long_nested_name_error(ty: &Type) -> Option<String> {
    match ty {
        Type::Array(element) => too_long_nested_name_error(element),
        Type::Struct(fields) => fields.iter().find_map(|field| {
            // the length first, as it settles almost every name
            let name = field.name.as_deref().filter(|name| {
                name.len() > 300
                    && !name.starts_with(GENERATED_FIELD_PREFIX)
                    && flexible_field_characters(name)
            });
            name.and_then(too_long_name_error)
                .or_else(|| too_long_nested_name_error(&field.ty))
        }),
        _ => None,
    }
}

pub(crate) fn renamed_column_error(new_name: &str) -> Option<String> {
    if !flexible_field_characters(new_name) {
        return Some(invalid_query_field_name(new_name));
    }
    too_long_name_error(new_name).or_else(|| reserved_field_name_error(new_name))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_published_field_is_named_by_its_position_when_its_own_name_cannot_stand() {
        let published = |names: &[&str]| {
            published_field_names(names)
                .into_iter()
                .map(Cow::into_owned)
                .collect::<Vec<_>>()
        };
        assert_eq!(published(&["a", "A"]), ["a", "_field_2"]);
        assert_eq!(published(&["a", "a"]), ["a", "_field_2"]);
        assert_eq!(published(&["", "b", ""]), ["_field_1", "b", "_field_3"]);
        assert_eq!(published(&["a", "b", "A"]), ["a", "b", "_field_3"]);
        assert_eq!(published(&["a", "A", "a"]), ["a", "_field_2", "_field_3"]);
        assert_eq!(published(&["", "_field_1"]), ["_field_1", "_field_2"]);
        assert_eq!(published(&["_field_2", ""]), ["_field_1", "_field_2"]);
        assert_eq!(published(&["_field_x", "_field"]), ["_field_1", "_field"]);
        assert_eq!(
            published(&["_Field_1", "x_field_1"]),
            ["_Field_1", "x_field_1"]
        );
        assert_eq!(
            published(&["a-b", "a/b", "a b", "a$", "a/b.c"]),
            ["a-b", "a/b", "a b", "_field_4", "_field_5"]
        );
        assert_eq!(
            published(&["_field_/", "_field_1/$"]),
            ["_field_/", "_field_2"]
        );
        assert_eq!(published_column_name("_field_/", 0), "_field_/");
        assert_eq!(published(&["ß", "SS"]), ["ß", "SS"]);
        assert_eq!(published(&["_FIELD_2", ""]), ["_FIELD_2", "_field_2"]);
    }
}
