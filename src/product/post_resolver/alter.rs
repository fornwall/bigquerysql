use super::*;
use crate::product::table_schema::schema_type_name;

pub(super) fn alter_column_set_data_type_compatibility(stmt: &r::Statement) -> Result<()> {
    let r::Statement::AlterObject(alter) = stmt else {
        return Ok(());
    };
    for action in &alter.alter_action_list {
        let r::AlterAction::AlterColumnSetDataType(set) = action else {
            continue;
        };
        let Some(existing_type) = &set.existing_type else {
            continue;
        };
        if let Some(message) = changed_collation(
            &set.column,
            existing_type,
            Some(&set.existing_collation_names),
            set.updated_annotations.as_ref(),
            false,
        ) {
            return refuse(message);
        }
        if !type_change_allowed(existing_type, &set.updated_type) {
            if contains_record(existing_type) {
                return refuse_schema_mismatch(
                    &alter.name_path,
                    "Incompatible field change within RECORD column",
                );
            }
            return refuse_schema_mismatch(
                &alter.name_path,
                format!(
                    "Field {} has changed type from {} to {}",
                    set.column,
                    schema_type_name(existing_type),
                    schema_type_name(&set.updated_type),
                ),
            );
        }
        if !parameter_trees_widen(
            existing_type,
            Some(&set.existing_type_parameters),
            &set.updated_type,
            Some(&set.updated_type_parameter_tree),
        ) {
            let detail = if contains_record(existing_type) {
                "Incompatible field change within RECORD column"
            } else {
                "Narrowing type parameters is not compatible"
            };
            return refuse_schema_mismatch(&alter.name_path, detail);
        }
    }
    Ok(())
}

fn changed_collation(
    path: &str,
    ty: &Type,
    existing: Option<&crate::types::CollationNameTree>,
    updated: Option<&r::ColumnAnnotations>,
    nested: bool,
) -> Option<String> {
    #[cfg(test)]
    crate::types::sharing_tests::record_visit();
    if existing.is_none_or(|names| !names.name.is_written() && names.children.is_empty())
        && updated.is_none_or(|annotations| {
            !annotations.collation_name.is_written() && annotations.child_list.is_empty()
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
                &format!("{path}.{}", field.name.as_deref().unwrap_or_default()),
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

fn refuse_schema_mismatch<T>(name_path: &[String], detail: impl Into<String>) -> Result<T> {
    Err(Error::product_restriction(None, detail).naming_the_schema_mismatched_table(name_path))
}

fn contains_record(ty: &Type) -> bool {
    match ty {
        Type::Struct(_) => true,
        Type::Array(element) => contains_record(element),
        _ => false,
    }
}

fn type_change_allowed(from: &Type, to: &Type) -> bool {
    if from.equals(to) || allowed_scalar_widening(from, to) {
        return true;
    }
    if let (Type::Struct(from_fields), Type::Struct(to_fields)) = (from, to)
        && from_fields.len() == to_fields.len()
        && from_fields.iter().zip(to_fields.iter()).all(|(from, to)| {
            from.name
                .as_deref()
                .unwrap_or("")
                .eq_ignore_ascii_case(to.name.as_deref().unwrap_or(""))
        })
    {
        for (from_field, to_field) in from_fields.iter().zip(to_fields.iter()) {
            if !type_change_allowed(&from_field.ty, &to_field.ty) {
                return false;
            }
        }
        return true;
    }
    false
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

fn parameter_trees_widen(
    from_type: &Type,
    from: Option<&TypeParameterTree>,
    to_type: &Type,
    to: Option<&TypeParameterTree>,
) -> bool {
    match (from_type, to_type) {
        (Type::Array(from_type), Type::Array(to_type)) => {
            from_type.equals(to_type)
                && parameter_trees_widen(from_type, tree_child(from, 0), to_type, tree_child(to, 0))
        }
        (Type::Struct(from_fields), Type::Struct(to_fields))
            if from_fields.len() == to_fields.len() =>
        {
            from_fields.iter().zip(to_fields.iter()).enumerate().all(
                |(index, (from_field, to_field))| {
                    parameter_trees_widen(
                        &from_field.ty,
                        tree_child(from, index),
                        &to_field.ty,
                        tree_child(to, index),
                    )
                },
            )
        }
        _ => parameters_widen(
            from_type,
            tree_parameters(from),
            to_type,
            tree_parameters(to),
        ),
    }
}

fn tree_parameters(tree: Option<&TypeParameterTree>) -> TypeParameters {
    tree.map_or_default(|tree| tree.parameters)
}

fn tree_child(tree: Option<&TypeParameterTree>, index: usize) -> Option<&TypeParameterTree> {
    tree.and_then(|tree| tree.children.get(index))
}

fn parameters_widen(
    from_type: &Type,
    from: TypeParameters,
    to_type: &Type,
    to: TypeParameters,
) -> bool {
    if to == TypeParameters::Unwritten {
        return true;
    }
    if matches!(
        to,
        TypeParameters::StringLength(ParameterBound::MaxKeyword)
            | TypeParameters::NumericDigits {
                precision: ParameterBound::MaxKeyword,
                ..
            }
    ) {
        return true;
    }
    match (from, to) {
        (TypeParameters::StringLength(from), TypeParameters::StringLength(to))
            if from_type == to_type && matches!(from_type, Type::String | Type::Bytes) =>
        {
            bound_grows(from, to)
        }
        (
            TypeParameters::NumericDigits {
                precision: from_precision,
                scale: from_scale,
            },
            TypeParameters::NumericDigits {
                precision: to_precision,
                scale: to_scale,
            },
        ) if matches!(from_type, Type::Numeric | Type::BigNumeric)
            && matches!(to_type, Type::Numeric | Type::BigNumeric) =>
        {
            to_scale >= from_scale
                && integer_digits_grow(from_precision, from_scale, to_precision, to_scale)
        }
        _ => false,
    }
}

fn bound_grows(from: ParameterBound, to: ParameterBound) -> bool {
    match (from, to) {
        (_, ParameterBound::MaxKeyword) => true,
        (ParameterBound::MaxKeyword, ParameterBound::Written(_)) => false,
        (ParameterBound::Written(from), ParameterBound::Written(to)) => to >= from,
    }
}

fn integer_digits_grow(
    from_precision: ParameterBound,
    from_scale: i64,
    to_precision: ParameterBound,
    to_scale: i64,
) -> bool {
    match (from_precision, to_precision) {
        (_, ParameterBound::MaxKeyword) => true,
        (ParameterBound::MaxKeyword, ParameterBound::Written(_)) => false,
        (ParameterBound::Written(from), ParameterBound::Written(to)) => {
            to - to_scale >= from - from_scale
        }
    }
}

pub(super) fn alter_object_mixed_actions(stmt: &r::Statement) -> Result<()> {
    let r::Statement::AlterObject(alter) = stmt else {
        return Ok(());
    };
    if !rejects_mixed_actions(alter.object) {
        return Ok(());
    }
    let mut classes: Vec<ActionClass> = Vec::new();
    for class in alter.alter_action_list.iter().map(ActionClass::of) {
        if !classes.contains(&class) {
            classes.push(class);
        }
    }
    if classes.len() < 2 {
        return Ok(());
    }
    let written: Vec<&str> = classes.iter().map(|class| class.describe()).collect();
    refuse(format!(
        "ALTER {} does not support mixing {} actions",
        alter.object.written(),
        written.join(" and ")
    ))
}

fn rejects_mixed_actions(object: r::AlterObject) -> bool {
    match object {
        r::AlterObject::Table | r::AlterObject::View | r::AlterObject::MaterializedView => true,
        r::AlterObject::Schema
        | r::AlterObject::ExternalSchema
        | r::AlterObject::Connection
        | r::AlterObject::Model => false,
    }
}

pub(super) fn alter_object_set_options_order(stmt: &r::Statement) -> Result<()> {
    let r::Statement::AlterObject(alter) = stmt else {
        return Ok(());
    };
    let actions = alter.alter_action_list.as_slice();
    let valid = match alter.object {
        r::AlterObject::Connection => matches!(actions, [r::AlterAction::SetOptions { .. }]),
        r::AlterObject::Table
        | r::AlterObject::View
        | r::AlterObject::MaterializedView
        | r::AlterObject::Schema
        | r::AlterObject::ExternalSchema
        | r::AlterObject::Model => actions.split_last().is_none_or(|(_, preceding)| {
            preceding
                .iter()
                .all(|action| !matches!(action, r::AlterAction::SetOptions { .. }))
        }),
    };
    if valid {
        Ok(())
    } else {
        refuse(set_options_order_refusal(alter.object))
    }
}

fn set_options_order_refusal(object: r::AlterObject) -> &'static str {
    match object {
        r::AlterObject::Table => "ALTER TABLE supports only one SET OPTIONS action",
        r::AlterObject::View => "ALTER VIEW supports only one SET OPTIONS action",
        r::AlterObject::MaterializedView => {
            "ALTER MATERIALIZED_VIEW supports only one SET OPTIONS action"
        }
        r::AlterObject::Schema => {
            "ALTER SCHEMA supports only one SET OPTIONS or SET DEFAULT COLLATE action"
        }
        r::AlterObject::ExternalSchema => {
            "ALTER EXTERNAL SCHEMA supports only one SET OPTIONS action"
        }
        r::AlterObject::Model => "ALTER MODEL supports only one SET OPTIONS action",
        r::AlterObject::Connection => {
            "ALTER CONNECTION supports only one SET OPTIONS() clause, which can contain multiple \
             option assignments"
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ActionClass {
    SetOptions,
    Constraint,
    Schema,
    SetDefaultCollate,
    AlterColumn,
    RenameTo,
}

impl ActionClass {
    fn of(action: &r::AlterAction) -> Self {
        match action {
            r::AlterAction::SetOptions { .. } => ActionClass::SetOptions,
            r::AlterAction::AddConstraint(_)
            | r::AlterAction::DropConstraint { .. }
            | r::AlterAction::DropPrimaryKey { .. } => ActionClass::Constraint,
            r::AlterAction::AddColumn(_)
            | r::AlterAction::DropColumn { .. }
            | r::AlterAction::RenameColumn { .. }
            | r::AlterAction::AlterColumnSetDataType(_) => ActionClass::Schema,
            r::AlterAction::SetCollate { .. } => ActionClass::SetDefaultCollate,
            r::AlterAction::AlterColumnOptions { .. }
            | r::AlterAction::AlterColumnDropNotNull { .. }
            | r::AlterAction::AlterColumnDropGenerated { .. }
            | r::AlterAction::AlterColumnDropDefault { .. }
            | r::AlterAction::AlterColumnSetDefault(_) => ActionClass::AlterColumn,
            r::AlterAction::Rebuild => unreachable!(
                "REBUILD resolves only onto an `AlterIndexStmt`, and `resolve_alter` refuses it \
                 for every object an `AlterObjectStmt` can name"
            ),
            r::AlterAction::RenameTo { .. } => ActionClass::RenameTo,
        }
    }

    fn describe(self) -> &'static str {
        match self {
            ActionClass::SetOptions => "SET OPTIONS",
            ActionClass::Constraint => "{ADD | DROP} {CONSTRAINT | PRIMARY KEY}",
            ActionClass::Schema => "{{ADD | DROP | RENAME} COLUMN | ALTER COLUMN SET DATA TYPE}",
            ActionClass::SetDefaultCollate => "SET DEFAULT COLLATE",
            ActionClass::AlterColumn => {
                "ALTER COLUMN {OPTIONS | DROP NOT NULL | SET DEFAULT | DROP DEFAULT | \
                 DROP GENERATED | SET GENERATED}"
            }
            ActionClass::RenameTo => "RENAME TO",
        }
    }
}

#[cfg(test)]
mod sharing_tests {
    use super::changed_collation;
    use crate::resolved::ColumnAnnotations;
    use crate::types::sharing_tests::{dag, measured};
    use crate::types::{CollationName, CollationNameTree, StructField, Type};

    #[test]
    fn absent_collation_annotations_do_not_expand_a_shared_catalog_type() {
        for depth in [4, 8, 16, 32] {
            let ty = dag(depth, Type::String);
            for (existing, updated) in [
                (None, None),
                (
                    Some(&CollationNameTree::default()),
                    Some(&ColumnAnnotations::default()),
                ),
            ] {
                let (change, visits) =
                    measured(|| changed_collation("root", &ty, existing, updated, false));
                assert!(change.is_none());
                assert_eq!(visits, 1);
            }
        }
    }

    #[test]
    fn sparse_collation_annotations_retain_nested_and_explicit_empty_changes() {
        let ty = Type::Struct(
            vec![
                StructField::named("unchanged", dag(16, Type::String)),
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
        let (change, visits) =
            measured(|| changed_collation("root", &ty, Some(&existing), None, false));
        assert!(change.unwrap().contains("root.changed"));
        assert_eq!(visits, 3);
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
