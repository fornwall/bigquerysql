use super::fields::field_name_of;
use super::*;
use crate::ascii::NameSet;
use crate::bigquery::table_schema::schema_type_name;
use std::mem::discriminant;

/// Checks that every `SET DATA TYPE` is the only one of its column, which no action drops, and keeps
/// its values.
///
/// BigQuery names a renamed field before a collation or a type parameter that an earlier action
/// changes, but not before an earlier change of a column with fields that it does not allow.
pub(super) fn data_type_compatibility(alter: &r::AlterObjectStmt) -> Result<()> {
    let mut first_failure = Ok(());
    let mut retyped = NameSet::default();
    for altered in altered_columns(&alter.alter_action_list) {
        let r::ColumnChange::SetDataType {
            existing: Some(existing),
            updated,
        } = &altered.change
        else {
            continue;
        };
        let column = &altered.column;
        reject_if(renamed_field(column, column, &existing.ty, &updated.ty))?;
        let is_dropped = alter.alter_action_list.iter().any(|action| {
            matches!(action, r::AlterAction::DropColumn { name, .. } if name.eq_ignore_case(column))
        });
        if is_dropped && !altered.is_if_exists {
            return reject_value(format!("Cannot update dropped column `{column}`."));
        }
        if !retyped.insert(column) {
            return reject_value(format!(
                "Cannot set column `{column}` data type multiple times."
            ));
        }
        let compatibility = column_compatibility(alter, existing, updated);
        let is_refused_record = compatibility.is_err() && existing.ty.nests_fields();
        first_failure = first_failure.and(compatibility);
        if is_refused_record {
            break;
        }
    }
    first_failure
}

fn column_compatibility(
    alter: &r::AlterObjectStmt,
    existing: &crate::Column,
    updated: &r::ColumnDefinition,
) -> Result<()> {
    reject_if(changed_collation(
        &updated.name,
        &existing.ty,
        Some(&existing.collation_names),
        updated.annotations.as_ref(),
        false,
    ))?;
    let is_compatible = type_change_allowed(&existing.ty, &updated.ty);
    if is_compatible && parameters_widen(&existing.type_parameters, &updated.type_parameter_tree())
    {
        return Ok(());
    }
    let problem = if existing.ty.nests_fields() {
        invalid!("Incompatible field change within RECORD column")
    } else if is_compatible {
        invalid!("Narrowing type parameters is not compatible")
    } else {
        invalid!(
            "Field {} has changed type from {} to {}",
            updated.name,
            schema_type_name(&existing.ty),
            schema_type_name(&updated.ty)
        )
    };
    Err(problem.with_object_path(alter.name_path.iter().map(String::as_str)))
}

/// The error for the first field of a `STRUCT` that has another name in a type with as many
/// fields.
fn renamed_field(path: &str, updated_path: &str, from: &Type, to: &Type) -> Option<String> {
    let (Type::Struct(from), Type::Struct(to)) = (from, to) else {
        return None;
    };
    if from.len() != to.len() {
        return None;
    }
    from.iter().zip(&**to).find_map(|(field, updated)| {
        let (name, updated_name) = (field_name_of(field), field_name_of(updated));
        let path = format!("{path}.{name}");
        let updated_path = format!("{updated_path}.{updated_name}");
        if name.eq_ignore_case(updated_name) {
            return renamed_field(&path, &updated_path, &field.ty, &updated.ty);
        }
        Some(format!(
            "Field `{path}` cannot be renamed to `{updated_path}` via SET DATA TYPE."
        ))
    })
}

fn changed_collation(
    path: &str,
    ty: &Type,
    existing: Option<&crate::types::CollationNameTree>,
    updated: Option<&r::ColumnAnnotations>,
    nested: bool,
) -> Option<String> {
    if existing.is_none_or(|names| !names.name.is_specified() && names.children.is_empty())
        && updated.is_none_or(|annotations| {
            !annotations.collation_name.is_specified() && annotations.child_list.is_empty()
        })
    {
        return None;
    }
    let old_child = |index| existing.and_then(|names| names.children.get(index));
    let new_child = |index| updated.and_then(|annotations| annotations.child_list.get(index));
    match ty {
        Type::Array(element) => {
            changed_collation(path, element, old_child(0), new_child(0), nested)
        }
        Type::Struct(fields) => fields.iter().enumerate().find_map(|(index, field)| {
            changed_collation(
                &format!("{path}.{}", field_name_of(field)),
                &field.ty,
                old_child(index),
                new_child(index),
                true,
            )
        }),
        _ => {
            let old_name = existing.and_then(|names| names.name.spec());
            let new_name = updated.and_then(|annotations| annotations.collation_name.spec());
            if old_name == new_name {
                return None;
            }
            let label = if nested { "Field" } else { "Column" };
            let render = |name: Option<&str>| {
                name.map_or_else(|| "NULL".to_owned(), |name| format!("'{name}'"))
            };
            Some(format!(
                "{label} `{path}` cannot change collation from {} to {} via SET DATA TYPE.",
                render(old_name),
                render(new_name),
            ))
        }
    }
}

fn type_change_allowed(from: &Type, to: &Type) -> bool {
    use Type::{BigNumeric, Float64, Int64, Numeric, Struct};
    match (from, to) {
        _ if from.equals(to) => true,
        (Int64, Numeric | BigNumeric | Float64) | (Numeric, BigNumeric | Float64) => true,
        (Struct(from), Struct(to)) => {
            from.len() == to.len()
                && from.iter().zip(&**to).all(|(from, to)| {
                    field_name_of(from).eq_ignore_case(field_name_of(to))
                        && type_change_allowed(&from.ty, &to.ty)
                })
        }
        _ => false,
    }
}

/// Whether a type with parameters `to` holds every value of one with `from`, where
/// [`type_change_allowed`] allows the change of the type itself.
fn parameters_widen(from: &TypeParameterTree, to: &TypeParameterTree) -> bool {
    use TypeParameters as P;
    let widens = match (from.parameters, to.parameters) {
        (_, to) if to.is_max() || !to.is_specified() => true,
        (P::StringLength(from), P::StringLength(to)) => to >= from,
        (
            P::NumericDigits { precision, scale },
            P::NumericDigits {
                precision: to_precision,
                scale: to_scale,
            },
        ) => to_scale >= scale && to_precision - to_scale >= precision - scale,
        _ => false,
    };
    let mut children = to.children.iter().enumerate();
    widens && children.all(|(at, to)| parameters_widen(from.child(at), to))
}

pub(super) fn mixed_actions(alter: &r::AlterObjectStmt) -> Result<()> {
    use ast::AlterObject as O;
    use r::AlterAction::SetOptions;
    let sets_options_once = matches!(alter.alter_action_list[..], [SetOptions { .. }]);
    if alter.object == O::Connection && !sets_options_once {
        reject!(
            "ALTER CONNECTION supports only one SET OPTIONS() clause, which can contain multiple \
             option assignments"
        );
    }
    if !matches!(alter.object, O::Table | O::View | O::MaterializedView) {
        return Ok(());
    }
    let mut groups: Vec<&str> = Vec::new();
    for group in alter.alter_action_list.iter().map(action_group) {
        if !groups.contains(&group) {
            groups.push(group);
        }
    }
    if groups.len() < 2 {
        return Ok(());
    }
    reject!(
        "ALTER {} does not support mixing {} actions",
        alter.object.sql(),
        groups.join(" and ")
    )
}

/// The error for the action at `at` where an earlier one does the same to the same column, but for
/// [`SET DATA TYPE`](data_type_compatibility).
pub(super) fn repeated_column_action(alter: &r::AlterObjectStmt, at: usize) -> Result<()> {
    let action = &alter.alter_action_list[at];
    let r::AlterAction::AlterColumn(altered) = action else {
        return Ok(());
    };
    if matches!(altered.change, r::ColumnChange::SetDataType { .. })
        || !altered_columns(&alter.alter_action_list[..at]).any(|earlier| {
            discriminant(&earlier.change) == discriminant(&altered.change)
                && earlier.column == altered.column
        })
    {
        return Ok(());
    }
    let name = action.sql();
    reject!(
        "ALTER {} supports only one {} statement for each column.",
        alter.object.sql(),
        name.find("DROP").map_or(name, |drop| &name[drop..])
    )
}

/// Two actions that BigQuery does not combine for one column.
pub(super) fn conflicting_column_actions(alter: &r::AlterObjectStmt) -> Result<()> {
    use r::ColumnChange as C;
    for (at, altered) in altered_columns(&alter.alter_action_list).enumerate() {
        let column = &altered.column;
        for earlier in altered_columns(&alter.alter_action_list).take(at) {
            if earlier.column != *column {
                continue;
            }
            let repeated = match (&earlier.change, &altered.change) {
                (C::SetGenerated { .. }, C::SetDefault { .. }) => {
                    return reject_value(format!(
                        "Cannot set default value for column {column}, which is an identity \
                         column."
                    ));
                }
                (C::SetDefault { .. }, C::SetGenerated { .. }) => {
                    return reject_value(format!(
                        "Cannot set identity column for column {column}, which has a default \
                         value."
                    ));
                }
                (C::SetDefault { .. }, C::DropDefault) | (C::DropDefault, C::SetDefault { .. }) => {
                    "DEFAULT"
                }
                (C::SetGenerated { .. }, C::DropGenerated)
                | (C::DropGenerated, C::SetGenerated { .. }) => "GENERATED",
                _ => continue,
            };
            return reject_value(format!(
                "Column {column} specified multiple times in ALTER COLUMN SET/DROP {repeated}"
            ));
        }
    }
    Ok(())
}

fn altered_columns(actions: &[r::AlterAction]) -> impl Iterator<Item = &r::AlterColumnAction> {
    actions.iter().filter_map(|action| match action {
        r::AlterAction::AlterColumn(altered) => Some(&**altered),
        _ => None,
    })
}

pub(super) fn action_after_set_options(alter: &r::AlterObjectStmt) -> Result<()> {
    let mut before_the_last = alter.alter_action_list.iter().rev().skip(1);
    if !before_the_last.any(|action| matches!(action, r::AlterAction::SetOptions { .. })) {
        return Ok(());
    }
    let (object, supported) = match alter.object {
        ast::AlterObject::MaterializedView => ("MATERIALIZED_VIEW", "SET OPTIONS"),
        ast::AlterObject::Schema => ("SCHEMA", "SET OPTIONS or SET DEFAULT COLLATE"),
        object => (object.sql(), "SET OPTIONS"),
    };
    reject!("ALTER {object} supports only one {supported} action")
}

const CHANGED_COLUMNS: &str = "{{ADD | DROP | RENAME} COLUMN | ALTER COLUMN SET DATA TYPE}";

/// The actions BigQuery lets one statement combine with `action`, as its error lists them.
fn action_group(action: &r::AlterAction) -> &'static str {
    match action {
        r::AlterAction::SetOptions { .. } => "SET OPTIONS",
        r::AlterAction::AddConstraint(_)
        | r::AlterAction::DropConstraint { .. }
        | r::AlterAction::DropPrimaryKey { .. } => "{ADD | DROP} {CONSTRAINT | PRIMARY KEY}",
        r::AlterAction::AddColumn(_)
        | r::AlterAction::DropColumn { .. }
        | r::AlterAction::RenameColumn { .. } => CHANGED_COLUMNS,
        r::AlterAction::SetCollate { .. } => "SET DEFAULT COLLATE",
        r::AlterAction::AlterColumn(altered) => match altered.change {
            r::ColumnChange::SetDataType { .. } => CHANGED_COLUMNS,
            _ => {
                "ALTER COLUMN {OPTIONS | DROP NOT NULL | SET DEFAULT | DROP DEFAULT | DROP \
                 GENERATED | SET GENERATED}"
            }
        },
        r::AlterAction::Rebuild
        | r::AlterAction::SetAs { .. }
        | r::AlterAction::SetCondition { .. }
        | r::AlterAction::AddReplica { .. }
        | r::AlterAction::DropReplica { .. } => {
            unreachable!("BigQuery refuses {} of a table or view", action.sql())
        }
        r::AlterAction::RenameTo { .. } => "RENAME TO",
    }
}

#[cfg(test)]
mod sharing_tests {
    use super::changed_collation;
    use crate::resolved::ColumnAnnotations;
    use crate::types::sharing_tests::{DEEP, dag};
    use crate::types::{CollationName, CollationNameTree, StructField, Type};

    #[test]
    fn absent_collation_annotations_do_not_expand_a_shared_catalog_type() {
        let ty = dag(DEEP, Type::String);
        for (existing, updated) in [
            (None, None),
            (
                Some(&CollationNameTree::default()),
                Some(&ColumnAnnotations::default()),
            ),
        ] {
            assert!(changed_collation("root", &ty, existing, updated, false).is_none());
        }
    }

    #[test]
    fn sparse_collation_annotations_retain_nested_and_explicit_empty_changes() {
        let ty = Type::Struct(
            vec![
                StructField::named("unchanged", dag(DEEP, Type::String)),
                StructField::named("changed", Type::String),
            ]
            .into(),
        );
        let existing = CollationNameTree {
            children: vec![
                CollationNameTree::default(),
                CollationNameTree {
                    name: CollationName::UndCi,
                    children: Vec::new(),
                },
            ],
            ..Default::default()
        };
        let change = changed_collation("root", &ty, Some(&existing), None, false);
        assert!(change.unwrap().contains("root.changed"));
        for name in [CollationName::Empty, CollationName::UndCi] {
            let updated = ColumnAnnotations {
                collation_name: name,
                ..Default::default()
            };
            assert!(
                changed_collation("root", &Type::String, None, Some(&updated), false).is_some()
            );
        }
    }
}
