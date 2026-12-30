use super::fields::field_name_of;
use super::*;
use crate::bigquery::table_schema::schema_type_name;

/// Checks that every `SET DATA TYPE` keeps the values of its column.
///
/// BigQuery names a renamed field before a collation or a type parameter that an earlier action
/// changes, but not before an earlier change of a column with fields that it does not allow.
pub(super) fn data_type_compatibility(alter: &r::AlterObjectStmt) -> Result<()> {
    let mut first_failure = Ok(());
    for action in &alter.alter_action_list {
        let r::AlterAction::AlterColumnSetDataType(set) = action else {
            continue;
        };
        let Some(existing_type) = &set.existing_type else {
            continue;
        };
        reject_if(renamed_field(
            &set.column,
            &set.column,
            existing_type,
            &set.updated_type,
        ))?;
        let compatibility = column_compatibility(alter, set, existing_type);
        let is_refused_record = compatibility.is_err() && existing_type.nests_fields();
        first_failure = first_failure.and(compatibility);
        if is_refused_record {
            break;
        }
    }
    first_failure
}

fn column_compatibility(
    alter: &r::AlterObjectStmt,
    set: &r::AlterColumnSetDataTypeAction,
    existing_type: &Type,
) -> Result<()> {
    reject_if(changed_collation(
        &set.column,
        existing_type,
        Some(&set.existing_collation_names),
        set.updated_annotations.as_ref(),
        false,
    ))?;
    let is_compatible = type_change_allowed(existing_type, &set.updated_type);
    let (existing, updated) = (
        &set.existing_type_parameters,
        &set.updated_type_parameter_tree,
    );
    if is_compatible && parameters_widen(existing, updated) {
        return Ok(());
    }
    let problem = if existing_type.nests_fields() {
        invalid!("Incompatible field change within RECORD column")
    } else if is_compatible {
        invalid!("Narrowing type parameters is not compatible")
    } else {
        invalid!(
            "Field {} has changed type from {} to {}",
            set.column,
            schema_type_name(existing_type),
            schema_type_name(&set.updated_type)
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
    if from.equals(to) || allowed_scalar_widening(from, to) {
        return true;
    }
    let (Type::Struct(from_fields), Type::Struct(to_fields)) = (from, to) else {
        return false;
    };
    from_fields.len() == to_fields.len()
        && from_fields.iter().zip(&**to_fields).all(|(from, to)| {
            field_name_of(from).eq_ignore_case(field_name_of(to))
                && type_change_allowed(&from.ty, &to.ty)
        })
}

fn allowed_scalar_widening(from: &Type, to: &Type) -> bool {
    matches!(
        (from, to),
        (
            Type::Int64,
            Type::Numeric | Type::BigNumeric | Type::Float64
        ) | (Type::Numeric, Type::BigNumeric | Type::Float64)
    )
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
    match alter.object {
        ast::AlterObject::Table | ast::AlterObject::View | ast::AlterObject::MaterializedView => {}
        ast::AlterObject::Connection
            if !matches!(
                alter.alter_action_list[..],
                [r::AlterAction::SetOptions { .. }]
            ) =>
        {
            reject!(
                "ALTER CONNECTION supports only one SET OPTIONS() clause, which can contain \
                 multiple option assignments"
            );
        }
        _ => return Ok(()),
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
    Err(invalid!(
        "ALTER {} does not support mixing {} actions",
        alter.object.sql(),
        groups.join(" and ")
    ))
}

/// The error for the action at `at` where an earlier one does the same to the same column.
pub(super) fn repeated_column_action(alter: &r::AlterObjectStmt, at: usize) -> Result<()> {
    let action = &alter.alter_action_list[at];
    let Some(column) = altered_column(action) else {
        return Ok(());
    };
    let sets_type = matches!(action, r::AlterAction::AlterColumnSetDataType(_));
    let mut earlier = alter.alter_action_list[..at].iter();
    if !earlier.any(|earlier| {
        std::mem::discriminant(earlier) == std::mem::discriminant(action)
            && altered_column(earlier).is_some_and(|earlier| {
                earlier == column || sets_type && earlier.eq_ignore_case(column)
            })
    }) {
        return Ok(());
    }
    if sets_type {
        return reject_value(format!(
            "Cannot set column `{column}` data type multiple times."
        ));
    }
    let name = action.sql();
    Err(invalid!(
        "ALTER {} supports only one {} statement for each column.",
        alter.object.sql(),
        name.find("DROP").map_or(name, |drop| &name[drop..])
    ))
}

/// Two actions that BigQuery does not combine for one column.
pub(super) fn conflicting_column_actions(alter: &r::AlterObjectStmt) -> Result<()> {
    use r::AlterAction as A;
    let actions = &alter.alter_action_list;
    for (at, action) in actions.iter().enumerate() {
        let Some(column) = altered_column(action) else {
            continue;
        };
        for earlier in &actions[..at] {
            if altered_column(earlier) != Some(column) {
                continue;
            }
            let repeated = match (earlier, action) {
                (A::AlterColumnSetGenerated { .. }, A::AlterColumnSetDefault(_)) => {
                    return reject_value(format!(
                        "Cannot set default value for column {column}, which is an identity \
                         column."
                    ));
                }
                (A::AlterColumnSetDefault(_), A::AlterColumnSetGenerated { .. }) => {
                    return reject_value(format!(
                        "Cannot set identity column for column {column}, which has a default \
                         value."
                    ));
                }
                (A::AlterColumnSetDefault(_), A::AlterColumnDropDefault { .. })
                | (A::AlterColumnDropDefault { .. }, A::AlterColumnSetDefault(_)) => "DEFAULT",
                (A::AlterColumnSetGenerated { .. }, A::AlterColumnDropGenerated { .. })
                | (A::AlterColumnDropGenerated { .. }, A::AlterColumnSetGenerated { .. }) => {
                    "GENERATED"
                }
                _ => continue,
            };
            return reject_value(format!(
                "Column {column} specified multiple times in ALTER COLUMN SET/DROP {repeated}"
            ));
        }
    }
    Ok(())
}

/// The column of an `ALTER COLUMN` action.
fn altered_column(action: &r::AlterAction) -> Option<&str> {
    match action {
        r::AlterAction::AlterColumnOptions { column, .. }
        | r::AlterAction::AlterColumnDropNotNull { column, .. }
        | r::AlterAction::AlterColumnDropDefault { column, .. }
        | r::AlterAction::AlterColumnDropGenerated { column, .. }
        | r::AlterAction::AlterColumnSetGenerated { column, .. } => Some(column),
        r::AlterAction::AlterColumnSetDataType(set) => Some(&set.column),
        r::AlterAction::AlterColumnSetDefault(set) => Some(&set.column),
        r::AlterAction::SetOptions { .. }
        | r::AlterAction::AddConstraint(_)
        | r::AlterAction::DropConstraint { .. }
        | r::AlterAction::DropPrimaryKey { .. }
        | r::AlterAction::AddColumn(_)
        | r::AlterAction::DropColumn { .. }
        | r::AlterAction::RenameColumn { .. }
        | r::AlterAction::RenameTo { .. }
        | r::AlterAction::SetCollate { .. }
        | r::AlterAction::SetCondition { .. }
        | r::AlterAction::AddReplica { .. }
        | r::AlterAction::DropReplica { .. }
        | r::AlterAction::Rebuild => None,
    }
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
    Err(invalid!(
        "ALTER {object} supports only one {supported} action"
    ))
}

/// The actions BigQuery lets one statement combine with `action`, as its error lists them.
fn action_group(action: &r::AlterAction) -> &'static str {
    match action {
        r::AlterAction::SetOptions { .. } => "SET OPTIONS",
        r::AlterAction::AddConstraint(_)
        | r::AlterAction::DropConstraint { .. }
        | r::AlterAction::DropPrimaryKey { .. } => "{ADD | DROP} {CONSTRAINT | PRIMARY KEY}",
        r::AlterAction::AddColumn(_)
        | r::AlterAction::DropColumn { .. }
        | r::AlterAction::RenameColumn { .. }
        | r::AlterAction::AlterColumnSetDataType(_) => {
            "{{ADD | DROP | RENAME} COLUMN | ALTER COLUMN SET DATA TYPE}"
        }
        r::AlterAction::SetCollate { .. } => "SET DEFAULT COLLATE",
        r::AlterAction::AlterColumnOptions { .. }
        | r::AlterAction::AlterColumnDropNotNull { .. }
        | r::AlterAction::AlterColumnDropGenerated { .. }
        | r::AlterAction::AlterColumnSetGenerated { .. }
        | r::AlterAction::AlterColumnDropDefault { .. }
        | r::AlterAction::AlterColumnSetDefault(_) => {
            "ALTER COLUMN {OPTIONS | DROP NOT NULL | SET DEFAULT | DROP DEFAULT | DROP GENERATED | \
             SET GENERATED}"
        }
        r::AlterAction::Rebuild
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
