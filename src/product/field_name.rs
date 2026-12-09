use crate::ascii::EqIgnoreCase as _;
use std::borrow::Cow;
use std::collections::HashSet;
use std::hash::{Hash, Hasher};

use crate::ascii::CaseInsensitiveName;
use crate::product::unicode::{
    MAX_FIELD_NAME_CHARS, flexible_field_characters, valid_declared_field_name,
};
use crate::types::Type;

pub(crate) const GENERATED_FIELD_PREFIX: &str = "_field_";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ReservedFieldPrefixes {
    SystemColumn,
    ChangeHistory,
}

impl ReservedFieldPrefixes {
    const ALL: [ReservedFieldPrefixes; 2] = [
        ReservedFieldPrefixes::SystemColumn,
        ReservedFieldPrefixes::ChangeHistory,
    ];

    const fn prefixes(self) -> &'static [&'static str] {
        match self {
            ReservedFieldPrefixes::SystemColumn => &[
                "_PARTITION",
                "_TABLE_",
                "_FILE_",
                "_ROW_TIMESTAMP",
                "__ROOT__",
                "_COLIDENTIFIER",
                "__DREMEL_PK_MERGED_STRUCT_",
            ],
            ReservedFieldPrefixes::ChangeHistory => &[
                "_CHANGE_TYPE",
                "_CHANGE_TIMESTAMP",
                "_ADJUSTED_CHANGE_TIMESTAMP",
                "_CHANGE_SEQUENCE_NUMBER",
            ],
        }
    }

    const fn spelled(self) -> &'static str {
        match self {
            ReservedFieldPrefixes::SystemColumn => {
                "_PARTITION, _TABLE_, _FILE_, _ROW_TIMESTAMP, __ROOT__, _COLIDENTIFIER, and \
                 __DREMEL_PK_MERGED_STRUCT_"
            }
            ReservedFieldPrefixes::ChangeHistory => {
                "_CHANGE_TYPE, _CHANGE_TIMESTAMP, _ADJUSTED_CHANGE_TIMESTAMP and \
                 _CHANGE_SEQUENCE_NUMBER"
            }
        }
    }

    fn reserves(self, name: &str) -> bool {
        self.prefixes().iter().any(|prefix| {
            name.get(..prefix.len())
                .is_some_and(|head| head.eq_ignore_case(prefix))
        })
    }

    fn reserving(name: &str) -> Option<ReservedFieldPrefixes> {
        ReservedFieldPrefixes::ALL
            .into_iter()
            .find(|family| family.reserves(name))
    }

    fn rejection(self, name: &str) -> String {
        format!(
            "Invalid field name \"{name}\". Field names are not allowed to start with the \
             (case-insensitive) prefixes {}",
            self.spelled()
        )
    }
}

/// The error BigQuery reports for a column or field named with a reserved prefix,
/// such as `_PARTITION` or `_CHANGE_TYPE`, compared case-insensitively; `None` for
/// an allowed name.
pub fn reserved_field_name_rejection(name: &str) -> Option<String> {
    ReservedFieldPrefixes::reserving(name).map(|family| family.rejection(name))
}

/// Like [`reserved_field_name_rejection`], but also checks the field names nested in `ty`'s
/// structs and arrays, reporting the first reserved one.
pub fn reserved_column_name_rejection(name: &str, ty: &Type) -> Option<String> {
    reserved_field_name_rejection(name).or_else(|| first_reserved_nested_field_name(ty))
}

fn first_reserved_nested_field_name(ty: &Type) -> Option<String> {
    match ty {
        Type::Array(element) => first_reserved_nested_field_name(element),
        Type::Struct(fields) => fields.iter().find_map(|field| match &field.name {
            Some(name) => reserved_column_name_rejection(name, &field.ty),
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
                || name.starts_with(GENERATED_FIELD_PREFIX)
                || !flexible_field_characters(name);
            if generated {
                Cow::Owned(generated_field_name(at))
            } else {
                Cow::Borrowed(name)
            }
        })
        .collect()
}

/// The name BigQuery reports in a result schema for the column at 0-based position
/// `at`: a name starting with `_field_` becomes `_field_N`, where `N` is `at + 1`.
pub fn published_column_name(name: &str, at: usize) -> Cow<'_, str> {
    if name.starts_with(GENERATED_FIELD_PREFIX) {
        Cow::Owned(generated_field_name(at))
    } else {
        Cow::Borrowed(name)
    }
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

pub(crate) fn rejected_renamed_column(new_name: &str) -> Option<String> {
    if !flexible_field_characters(new_name) {
        return Some(invalid_query_field_name(new_name));
    }
    if new_name.chars().count() > MAX_FIELD_NAME_CHARS {
        return Some(strictly_invalid_field_name(new_name));
    }
    reserved_field_name_rejection(new_name)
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
            published(&["a-b", "a/b", "a b", "a$", "a.b"]),
            ["a-b", "_field_2", "a b", "_field_4", "_field_5"]
        );
        assert_eq!(published(&["ß", "SS"]), ["ß", "SS"]);
        assert_eq!(published(&["_FIELD_2", ""]), ["_FIELD_2", "_field_2"]);
    }

    #[test]
    fn a_published_column_is_renamed_only_for_the_generated_prefix() {
        assert_eq!(published_column_name("_field_5", 0), "_field_1");
        assert_eq!(published_column_name("_field_x", 1), "_field_2");
        assert_eq!(published_column_name("_FIELD_1", 1), "_FIELD_1");
        assert_eq!(published_column_name("f0_", 0), "f0_");
        assert_eq!(published_column_name("a.b", 0), "a.b");
    }

    #[test]
    fn a_name_is_reserved_by_its_leading_prefix_however_it_is_cased() {
        for (name, family) in [
            ("_partitiontime", ReservedFieldPrefixes::SystemColumn),
            (
                "__Dremel_Pk_Merged_Struct_",
                ReservedFieldPrefixes::SystemColumn,
            ),
            ("_CHANGE_TYPE", ReservedFieldPrefixes::ChangeHistory),
            (
                "_change_sequence_numberx",
                ReservedFieldPrefixes::ChangeHistory,
            ),
            (
                "_Adjusted_Change_TimestampZ",
                ReservedFieldPrefixes::ChangeHistory,
            ),
        ] {
            assert_eq!(
                ReservedFieldPrefixes::reserving(name),
                Some(family),
                "{name}"
            );
        }
        for name in [
            "_CHANGE",
            "_CHANGE_",
            "_CHANGE_TYP",
            "_ADJUSTED_CHANGE",
            "__CHANGE_TYPE",
            "x_CHANGE_TYPE",
            "__DREMEL_PK_MERGED_STRUCT",
            "_IS_DELETED",
            "",
            "é_CHANGE_TYPE",
        ] {
            assert_eq!(ReservedFieldPrefixes::reserving(name), None, "{name}");
        }
    }
}
