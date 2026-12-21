use super::*;
use crate::bigquery::table_schema::schema_type_name;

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
            return reject(message);
        }
        if !type_change_allowed(existing_type, &set.updated_type) {
            if existing_type.nests_fields() {
                return reject_schema_mismatch(
                    &alter.name_path,
                    "Incompatible field change within RECORD column",
                );
            }
            return reject_schema_mismatch(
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
            let detail = if existing_type.nests_fields() {
                "Incompatible field change within RECORD column"
            } else {
                "Narrowing type parameters is not compatible"
            };
            return reject_schema_mismatch(&alter.name_path, detail);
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

fn reject_schema_mismatch<T>(name_path: &[String], detail: impl Into<String>) -> Result<T> {
    Err(Error::product_restriction(None, detail)
        .with_object_path(name_path.iter().map(String::as_str)))
}

fn type_change_allowed(from: &Type, to: &Type) -> bool {
    if from.equals(to) || allowed_scalar_widening(from, to) {
        return true;
    }
    let (Type::Struct(from_fields), Type::Struct(to_fields)) = (from, to) else {
        return false;
    };
    from_fields.len() == to_fields.len()
        && from_fields.iter().zip(to_fields.iter()).all(|(from, to)| {
            from.name
                .as_deref()
                .unwrap_or("")
                .eq_ignore_case(to.name.as_deref().unwrap_or(""))
        })
        && from_fields
            .iter()
            .zip(to_fields.iter())
            .all(|(from, to)| type_change_allowed(&from.ty, &to.ty))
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
    if matches!(
        to,
        TypeParameters::Unspecified
            | TypeParameters::StringLength(ParameterBound::MaxKeyword)
            | TypeParameters::NumericDigits {
                precision: ParameterBound::MaxKeyword,
                ..
            }
    ) {
        return true;
    }
    let digits = |bound| match bound {
        ParameterBound::MaxKeyword => i64::MAX,
        ParameterBound::Integer(digits) => digits,
    };
    match (from, to) {
        (TypeParameters::StringLength(from), TypeParameters::StringLength(to))
            if from_type == to_type && matches!(from_type, Type::String | Type::Bytes) =>
        {
            digits(to) >= digits(from)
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
                && digits(to_precision) - to_scale >= digits(from_precision) - from_scale
        }
        _ => false,
    }
}

pub(super) fn alter_object_mixed_actions(stmt: &r::Statement) -> Result<()> {
    let r::Statement::AlterObject(alter) = stmt else {
        return Ok(());
    };
    match alter.object {
        r::AlterObject::Table | r::AlterObject::View | r::AlterObject::MaterializedView => {}
        r::AlterObject::Connection
            if !matches!(
                alter.alter_action_list[..],
                [r::AlterAction::SetOptions { .. }]
            ) =>
        {
            return reject(
                "ALTER CONNECTION supports only one SET OPTIONS() clause, which can contain \
                 multiple option assignments",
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
    reject(format!(
        "ALTER {} does not support mixing {} actions",
        alter.object.written(),
        groups.join(" and ")
    ))
}

pub(super) fn action_after_set_options(stmt: &r::Statement) -> Result<()> {
    let r::Statement::AlterObject(alter) = stmt else {
        return Ok(());
    };
    let mut before_the_last = alter.alter_action_list.iter().rev().skip(1);
    if !before_the_last.any(|action| matches!(action, r::AlterAction::SetOptions { .. })) {
        return Ok(());
    }
    let (object, supported) = match alter.object {
        r::AlterObject::MaterializedView => ("MATERIALIZED_VIEW", "SET OPTIONS"),
        r::AlterObject::Schema => ("SCHEMA", "SET OPTIONS or SET DEFAULT COLLATE"),
        object => (object.written(), "SET OPTIONS"),
    };
    reject(format!(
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
        | r::AlterAction::AlterColumnDropDefault { .. }
        | r::AlterAction::AlterColumnSetDefault(_) => {
            "ALTER COLUMN {OPTIONS | DROP NOT NULL | SET DEFAULT | DROP DEFAULT | \
             DROP GENERATED | SET GENERATED}"
        }
        r::AlterAction::Rebuild => unreachable!(
            "REBUILD resolves only onto an `AlterIndexStmt`, and `resolve_alter` rejects it \
             for every object an `AlterObjectStmt` can name"
        ),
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
