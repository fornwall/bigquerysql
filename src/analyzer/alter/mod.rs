mod columns;

use super::Analyzer;
use super::ddl::{ColumnIndex, identifier_vector, resolve_default_collation};
use crate::ascii::EqIgnoreCase as _;
use crate::ascii::NameSet;
use crate::ast;
use crate::bigquery::ddl_option::OptionTarget;
use crate::bigquery::field_name::rejected_renamed_column;
use crate::error::{Error, Result, Span};
use crate::resolved as r;
use std::borrow::Cow;
use std::sync::Arc;

type CatalogTable = Arc<dyn crate::catalog::Table>;

/// The column of `table` named `name`, compared without case.
fn column_named<'t>(table: &'t CatalogTable, name: &str) -> Option<&'t crate::catalog::Column> {
    table
        .columns()
        .iter()
        .find(|column| column.name.eq_ignore_case(name))
}

pub(crate) fn if_exists_error(stmt: &ast::AlterStatement) -> Option<Error> {
    if stmt.kind != ast::AlterKind::Table || !stmt.is_if_exists {
        return None;
    }
    let changes = stmt
        .actions
        .actions
        .iter()
        .find_map(|action| match action {
            ast::AlterAction::AddConstraint { .. }
            | ast::AlterAction::DropConstraint { .. }
            | ast::AlterAction::DropPrimaryKey { .. } => Some("constraint changes"),
            ast::AlterAction::AddColumn(_)
            | ast::AlterAction::DropColumn { .. }
            | ast::AlterAction::RenameColumn { .. } => Some("schema changes"),
            ast::AlterAction::AlterColumn(column) => {
                matches!(column.kind, ast::AlterColumnKind::SetDataType(_))
                    .then_some("schema changes")
            }
            _ => None,
        })?;
    Some(Error::invalid_clause(
        Some(stmt.span),
        format!("ALTER TABLE with {changes} does not support IF EXISTS clause"),
    ))
}

pub(crate) fn view_action_error(stmt: &ast::AlterStatement) -> Option<Error> {
    if stmt.kind != ast::AlterKind::View {
        return None;
    }
    stmt.actions.actions.iter().find_map(unknown_to_views)
}

/// The error for an action that BigQuery names as one views do not support.
fn unknown_to_views(action: &ast::AlterAction) -> Option<Error> {
    let name = match action {
        ast::AlterAction::AlterColumn(column)
            if matches!(
                column.kind,
                ast::AlterColumnKind::SetGenerated(_) | ast::AlterColumnKind::SetOptions(_)
            ) =>
        {
            return None;
        }
        ast::AlterAction::RenameColumn { .. } => "ALTER COLUMN RENAME COLUMN".into(),
        ast::AlterAction::AddColumn(_)
        | ast::AlterAction::DropColumn { .. }
        | ast::AlterAction::RenameTo { .. }
        | ast::AlterAction::SetCollate { .. }
        | ast::AlterAction::AlterColumn(_) => action_name(action),
        _ => return None,
    };
    Some(Error::feature_not_enabled(
        Some(action.span()),
        format!("{name} not supported in ALTER VIEW"),
    ))
}

impl Analyzer<'_> {
    pub(super) fn resolve_alter(&mut self, stmt: &ast::AlterStatement) -> Result<r::Statement> {
        let object = resolved_object(stmt.kind);
        if let Some(error) = if_exists_error(stmt) {
            return Err(error);
        }
        let name_path = identifier_vector(&stmt.name);
        if object == r::AlterObject::ExternalSchema {
            super::ddl::namespace::reject_unplaceable_dataset_namespace(&name_path)?;
        }

        let actions = &stmt.actions.actions;
        let mut alter = Alter {
            stmt,
            object,
            table: self.find_table(&stmt.name),
            earlier_actions: &[],
            renamed_columns: NameSet::default(),
            new_column_names: Vec::new(),
        };
        if object == r::AlterObject::View {
            for action in actions {
                alter.check_view_action(action)?;
            }
            if let Ok(view) = &alter.table
                && alter.alters_a_column()
            {
                self.read_view_body(&stmt.name, &**view)?;
            }
        }
        let mut alter_action_list = Vec::with_capacity(actions.len());
        for (index, action) in actions.iter().enumerate() {
            alter.earlier_actions = &actions[..index];
            alter.reject_rename_column_beside_other_action(action)?;
            alter_action_list.push(self.resolve_alter_action(action, &mut alter)?);
        }
        alter.reject_drop_with_unknown_result()?;

        if object == r::AlterObject::Table
            && let [r::AlterAction::SetOptions { option_list }] = alter_action_list.as_mut_slice()
        {
            if alter.table.as_ref().is_ok_and(|table| table.is_temporary()) {
                return Err(Error::product_restriction(
                    None,
                    crate::bigquery::temporary_table::ALTER_TABLE_ON_A_TEMPORARY_TABLE_IS_NOT_SUPPORTED,
                ));
            }
            return Ok(r::Statement::AlterTableSetOptions(
                r::AlterTableSetOptionsStmt {
                    hint_list: Vec::new(),
                    name_path,
                    option_list: std::mem::take(option_list),
                    is_if_exists: stmt.is_if_exists,
                },
            ));
        }
        Ok(r::Statement::AlterObject(r::AlterObjectStmt {
            hint_list: Vec::new(),
            object,
            name_path,
            alter_action_list,
            is_if_exists: stmt.is_if_exists,
        }))
    }

    fn resolve_alter_action<'a>(
        &mut self,
        action: &'a ast::AlterAction,
        alter: &mut Alter<'a>,
    ) -> Result<r::AlterAction> {
        match action {
            ast::AlterAction::Rebuild { .. }
            | ast::AlterAction::SetAs { .. }
            | ast::AlterAction::SetCondition { .. } => Err(alter.unsupported(action)),
            ast::AlterAction::AddColumn(_)
            | ast::AlterAction::DropColumn { .. }
            | ast::AlterAction::RenameColumn { .. }
            | ast::AlterAction::RenameTo { .. }
                if alter.object != r::AlterObject::Table =>
            {
                Err(alter.unsupported(action))
            }
            ast::AlterAction::SetCollate { .. }
                if !matches!(alter.object, r::AlterObject::Table | r::AlterObject::Schema) =>
            {
                Err(alter.unsupported(action))
            }
            ast::AlterAction::AddConstraint { .. }
            | ast::AlterAction::DropConstraint { .. }
            | ast::AlterAction::DropPrimaryKey { .. }
            | ast::AlterAction::AddSubEntity(_)
            | ast::AlterAction::AlterSubEntity(_)
            | ast::AlterAction::DropSubEntity { .. }
                if alter.object == r::AlterObject::Model =>
            {
                Err(Error::invalid_clause(
                    Some(action.span()),
                    format!("ALTER MODEL does not support {}", action_name(action)),
                ))
            }

            ast::AlterAction::SetOptions { options, .. } => {
                let target = match alter.object {
                    r::AlterObject::View => OptionTarget::View,
                    r::AlterObject::Schema => OptionTarget::Schema,
                    r::AlterObject::Connection => OptionTarget::AlterConnection,
                    r::AlterObject::ExternalSchema => OptionTarget::AlterExternalSchema,
                    r::AlterObject::MaterializedView => OptionTarget::AlterMaterializedView,
                    r::AlterObject::Table | r::AlterObject::Model => {
                        OptionTarget::AlterTableSetOptions
                    }
                };
                Ok(r::AlterAction::SetOptions {
                    option_list: self.resolve_options_list(Some(options), Some(target))?,
                })
            }
            ast::AlterAction::DropConstraint {
                is_if_exists, name, ..
            } => {
                alter.constraint_table()?;
                Ok(r::AlterAction::DropConstraint {
                    is_if_exists: *is_if_exists,
                    name: name.name.clone(),
                })
            }
            ast::AlterAction::DropPrimaryKey { is_if_exists, .. } => {
                alter.constraint_table()?;
                Ok(r::AlterAction::DropPrimaryKey {
                    is_if_exists: *is_if_exists,
                })
            }
            ast::AlterAction::AddConstraint {
                is_if_not_exists,
                constraint,
                span,
            } => {
                if is_primary_key(constraint)
                    && alter.earlier_actions.iter().any(|earlier| {
                        matches!(earlier, ast::AlterAction::AddConstraint { constraint, .. }
                            if is_primary_key(constraint))
                    })
                {
                    return Err(Error::invalid_clause(
                        Some(*span),
                        "ALTER TABLE only supports one ADD PRIMARY KEY action",
                    ));
                }
                let table = alter.constraint_table()?.cloned();
                if alter.object != r::AlterObject::Table
                    && let ast::TableConstraint::ForeignKey(fk) = &**constraint
                {
                    return Err(constraint_table_not_found(&fk.reference.path));
                }
                Ok(r::AlterAction::AddConstraint(r::AddConstraintAction {
                    is_if_not_exists: *is_if_not_exists,
                    constraint: self.resolve_added_constraint(
                        constraint,
                        table.as_deref(),
                        *span,
                    )?,
                    table,
                }))
            }
            ast::AlterAction::AlterConstraint { .. } => Err(alter.alter_constraint_error(action)),
            ast::AlterAction::AddColumn(add) => self.resolve_add_column(add, alter),
            ast::AlterAction::DropColumn {
                is_if_exists, name, ..
            } => alter.resolve_drop_column(*is_if_exists, name),
            ast::AlterAction::RenameColumn {
                is_if_exists,
                name,
                new_name,
                ..
            } => {
                let renamed = alter.resolve_rename_column(*is_if_exists, name, new_name)?;
                self.defer_field_name_error(rejected_renamed_column(&new_name.name));
                Ok(renamed)
            }
            ast::AlterAction::RenameTo { name, span } => {
                if alter
                    .earlier_actions
                    .iter()
                    .any(|earlier| matches!(earlier, ast::AlterAction::RenameTo { .. }))
                {
                    return Err(Error::invalid_clause(
                        Some(*span),
                        "Multiple RENAME TO actions are not supported",
                    ));
                }
                Ok(r::AlterAction::RenameTo {
                    new_path: identifier_vector(name),
                })
            }
            ast::AlterAction::SetCollate { collate, .. } => Ok(r::AlterAction::SetCollate {
                collation_name: resolve_default_collation(collate)?,
            }),
            ast::AlterAction::AlterColumn(column) => self.resolve_alter_column(column, alter),
            ast::AlterAction::AddSubEntity(_)
            | ast::AlterAction::AlterSubEntity(_)
            | ast::AlterAction::DropSubEntity { .. } => Err(Error::unsupported(format!(
                "adding, altering or dropping a nested object in ALTER {} (BigQuery reports \
                 `<type> is not a supported nested object type` for every type tried so far, and \
                 which types it supports is not known)",
                alter.object.written(),
            ))),
            ast::AlterAction::GrantTo(_)
            | ast::AlterAction::FilterUsing(_)
            | ast::AlterAction::RevokeFrom(_)
            | ast::AlterAction::RestrictTo(_)
            | ast::AlterAction::AddToRestricteeList(_)
            | ast::AlterAction::RemoveFromRestricteeList(_) => unreachable!(
                "only ALTER ROW ACCESS POLICY and ALTER PRIVILEGE RESTRICTION parse these actions"
            ),
        }
    }

    fn resolve_added_constraint(
        &mut self,
        constraint: &ast::TableConstraint,
        table: Option<&dyn crate::catalog::Table>,
        span: Span,
    ) -> Result<r::Constraint> {
        match (constraint, table.map(ColumnIndex::of_table)) {
            (ast::TableConstraint::Check(_), _) => Err(Error::feature_not_enabled(
                Some(span),
                "CHECK CONSTRAINT is not supported",
            )),
            (ast::TableConstraint::PrimaryKey(_), None) => Err(Error::invalid_clause(
                Some(span),
                "A path_expression is required for ADD PRIMARY KEY actions",
            )),
            (ast::TableConstraint::PrimaryKey(key), Some(columns)) => self
                .resolve_primary_key_spec(key, &columns)
                .map(r::Constraint::PrimaryKey),
            (ast::TableConstraint::ForeignKey(key), Some(columns)) => self
                .resolve_foreign_key_table_constraint(key, &columns)
                .map(r::Constraint::ForeignKey),
            (ast::TableConstraint::ForeignKey(_), None) => {
                unreachable!("ALTER TABLE rejects IF EXISTS beside a constraint change")
            }
        }
    }
}

/// An `ALTER` statement whose actions are being resolved in order.
struct Alter<'a> {
    stmt: &'a ast::AlterStatement,
    object: r::AlterObject,
    table: Result<CatalogTable>,
    /// The actions ahead of the one being resolved.
    earlier_actions: &'a [ast::AlterAction],
    /// The table's columns that earlier actions renamed, by their names in the catalog.
    renamed_columns: NameSet<'a>,
    /// The present names of the columns that earlier actions renamed.
    new_column_names: Vec<&'a str>,
}

impl Alter<'_> {
    /// The altered table, or `None` where `IF EXISTS` allows it to be missing.
    fn table_or_none(&self) -> Result<Option<&CatalogTable>> {
        match &self.table {
            Ok(table) => Ok(Some(table)),
            Err(_) if self.stmt.is_if_exists => Ok(None),
            Err(error) => Err(error.clone()),
        }
    }

    fn alters_a_column(&self) -> bool {
        let mut actions = self.stmt.actions.actions.iter();
        actions.any(|action| matches!(action, ast::AlterAction::AlterColumn(_)))
    }

    /// Whether BigQuery finds no table for the statement's constraint actions, as it does for
    /// a view unless the statement also alters a column.
    fn hides_table_from_constraints(&self) -> bool {
        self.object == r::AlterObject::MaterializedView
            || self.object == r::AlterObject::View && !self.alters_a_column()
    }

    fn constraint_table(&self) -> Result<Option<&CatalogTable>> {
        if !self.hides_table_from_constraints() {
            self.table_or_none()
        } else if self.stmt.is_if_exists {
            Ok(None)
        } else {
            Err(constraint_table_not_found(&self.stmt.name))
        }
    }

    fn reject_drop_with_unknown_result(&self) -> Result<()> {
        let actions = &self.stmt.actions.actions;
        let drops_a_constraint = actions.iter().any(|action| {
            matches!(
                action,
                ast::AlterAction::DropConstraint { .. } | ast::AlterAction::DropPrimaryKey { .. }
            )
        });
        let sets_options = actions
            .iter()
            .any(|action| matches!(action, ast::AlterAction::SetOptions { .. }));
        if drops_a_constraint
            && !sets_options
            && self.stmt.is_if_exists
            && self.hides_table_from_constraints()
        {
            return Err(Error::unsupported(format!(
                "a constraint dropped by ALTER {} IF EXISTS beside no ALTER COLUMN or SET \
                 OPTIONS action (real BigQuery answers internal error 80038528)",
                self.object.written()
            )));
        }
        Ok(())
    }

    fn check_view_action(&self, action: &ast::AlterAction) -> Result<()> {
        if let Some(error) = unknown_to_views(action) {
            return Err(error);
        }
        match action {
            ast::AlterAction::AlterConstraint { .. } => Err(self.alter_constraint_error(action)),
            ast::AlterAction::AlterColumn(column) => self.check_column_action(column),
            ast::AlterAction::Rebuild { .. } | ast::AlterAction::SetAs { .. } => {
                Err(self.unsupported(action))
            }
            _ => Ok(()),
        }
    }

    fn check_column_action(&self, action: &ast::AlterColumnAction) -> Result<()> {
        let message = match (self.object, &action.kind) {
            (r::AlterObject::Table, ast::AlterColumnKind::SetGenerated(_)) => {
                "ALTER TABLE does not support ALTER COLUMN SET GENERATED"
            }
            (r::AlterObject::MaterializedView, ast::AlterColumnKind::SetOptions(_)) => {
                "ALTER MATERIALIZED VIEW does not support ALTER COLUMN SET OPTIONS"
            }
            (r::AlterObject::Table, _)
            | (r::AlterObject::View, ast::AlterColumnKind::SetOptions(_)) => return Ok(()),
            (object, kind) => return Err(unsupported_action(object, column_action_name(kind))),
        };
        Err(Error::feature_not_enabled(Some(action.span), message))
    }

    /// BigQuery rejects every `ALTER CONSTRAINT` action, naming the statement and the action.
    fn alter_constraint_error(&self, action: &ast::AlterAction) -> Error {
        Error::feature_not_enabled(
            Some(action.span()),
            format!(
                "ALTER {} {} is not supported",
                self.object.written(),
                action_name(action)
            ),
        )
    }

    fn unsupported(&self, action: &ast::AlterAction) -> Error {
        unsupported_action(self.object, &action_name(action))
    }

    fn reject_rename_column_beside_other_action(&self, action: &ast::AlterAction) -> Result<()> {
        let renames = |action| matches!(action, &ast::AlterAction::RenameColumn { .. });
        let Some(first) = self.earlier_actions.first() else {
            return Ok(());
        };
        if self.object != r::AlterObject::Table || renames(first) == renames(action) {
            return Ok(());
        }
        let other = if renames(action) {
            "other alter actions"
        } else {
            "RENAME COLUMN"
        };
        Err(Error::invalid_clause(
            Some(action.span()),
            format!(
                "ALTER TABLE does not support combining {} with {other}",
                action_name(action)
            ),
        ))
    }
}

fn is_primary_key(constraint: &ast::TableConstraint) -> bool {
    matches!(constraint, ast::TableConstraint::PrimaryKey(_))
}

fn constraint_table_not_found(name: &ast::PathExpression) -> Error {
    Error::constraint_table_not_found(
        Some(name.span),
        format!("Table not found: {}", name.to_sql()),
    )
    .naming_the_unresolved_object_path(&super::name_strs(name))
}

fn unsupported_action(object: r::AlterObject, action: &str) -> Error {
    let object = object.written();
    Error::unsupported(format!(
        "`ALTER {object} ... {action}` (GoogleSQL rejects it as `ALTER {object} does not support \
         {action}`, while BigQuery rejects it with a different message)"
    ))
}

fn column_action_name(kind: &ast::AlterColumnKind) -> &'static str {
    match kind {
        ast::AlterColumnKind::SetDataType(_) => "ALTER COLUMN SET DATA TYPE",
        ast::AlterColumnKind::SetOptions(_) => "ALTER COLUMN SET OPTIONS",
        ast::AlterColumnKind::SetDefault(_) => "ALTER COLUMN SET DEFAULT",
        ast::AlterColumnKind::DropDefault => "ALTER COLUMN DROP DEFAULT",
        ast::AlterColumnKind::DropNotNull => "ALTER COLUMN DROP NOT NULL",
        ast::AlterColumnKind::SetGenerated(_) => "ALTER COLUMN SET GENERATED",
        ast::AlterColumnKind::DropGenerated => "ALTER COLUMN DROP GENERATED",
    }
}

/// The action's keywords, as error messages name it.
pub(super) fn action_name(action: &ast::AlterAction) -> Cow<'static, str> {
    let name = match action {
        ast::AlterAction::SetOptions { .. } => "SET OPTIONS",
        ast::AlterAction::SetCollate { .. } => "SET DEFAULT COLLATE",
        ast::AlterAction::SetAs { .. } => "SET AS",
        ast::AlterAction::SetCondition { .. } => "SET CONDITION",
        ast::AlterAction::AddColumn(_) => "ADD COLUMN",
        ast::AlterAction::DropColumn { .. } => "DROP COLUMN",
        ast::AlterAction::RenameColumn { .. } => "RENAME COLUMN",
        ast::AlterAction::AlterColumn(a) => column_action_name(&a.kind),
        ast::AlterAction::AddConstraint { .. } => "ADD CONSTRAINT",
        ast::AlterAction::DropConstraint { .. } => "DROP CONSTRAINT",
        ast::AlterAction::DropPrimaryKey { .. } => "DROP PRIMARY KEY",
        ast::AlterAction::AlterConstraint { kind, .. } => match kind {
            ast::AlterConstraintKind::Enforcement => "ALTER CONSTRAINT [NOT] ENFORCED",
            ast::AlterConstraintKind::SetOptions(_) => "ALTER CONSTRAINT SET OPTIONS",
        },
        ast::AlterAction::RenameTo { .. } => "RENAME TO",
        ast::AlterAction::Rebuild { .. } => "REBUILD",
        ast::AlterAction::GrantTo(_) => "GRANT TO",
        ast::AlterAction::FilterUsing(_) => "FILTER USING",
        ast::AlterAction::RevokeFrom(_) => "REVOKE FROM",
        ast::AlterAction::RestrictTo(_) => "RESTRICT TO",
        ast::AlterAction::AddToRestricteeList(_) => "ADD RESTRICTEES",
        ast::AlterAction::RemoveFromRestricteeList(_) => "REMOVE RESTRICTEES",
        ast::AlterAction::AddSubEntity(a) => return format!("ADD {}", a.entity_type.name).into(),
        ast::AlterAction::AlterSubEntity(a) => {
            return format!("ALTER {}", a.entity_type.name).into();
        }
        ast::AlterAction::DropSubEntity { entity_type, .. } => {
            return format!("DROP {}", entity_type.name).into();
        }
    };
    name.into()
}

fn resolved_object(kind: ast::AlterKind) -> r::AlterObject {
    match kind {
        ast::AlterKind::Table => r::AlterObject::Table,
        ast::AlterKind::View => r::AlterObject::View,
        ast::AlterKind::MaterializedView => r::AlterObject::MaterializedView,
        ast::AlterKind::Schema => r::AlterObject::Schema,
        ast::AlterKind::ExternalSchema => r::AlterObject::ExternalSchema,
        ast::AlterKind::Connection => r::AlterObject::Connection,
        ast::AlterKind::Model => r::AlterObject::Model,
        ast::AlterKind::ApproxView | ast::AlterKind::Database | ast::AlterKind::Sequence => {
            unreachable!(
                "`resolve` rejects `{}` before it reaches the resolver",
                kind.node_name(),
            )
        }
    }
}
