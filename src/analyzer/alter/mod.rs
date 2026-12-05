mod columns;
mod gates;

pub(super) use gates::written_alter_action;

use super::Analyzer;
use super::ddl::{ColumnIndex, identifier_vector, resolve_default_collation};
use crate::ascii::NameSet;
use crate::ast;
use crate::error::{Error, Result, Span};
use crate::product::ddl_option::OptionSite;
use crate::product::field_name::a_refused_renamed_column;
use crate::resolved as r;
use std::sync::Arc;

type CatalogTable = Arc<dyn crate::catalog::Table>;

pub fn alter_table_if_exists_refusal(statement: &ast::Statement) -> Option<Error> {
    let ast::StatementKind::Alter(stmt) = &statement.kind else {
        return None;
    };
    refused_if_exists(stmt)
}

fn refused_if_exists(stmt: &ast::AlterStatement) -> Option<Error> {
    if stmt.kind != ast::AlterKind::Table || !stmt.is_if_exists {
        return None;
    }
    let change = stmt.actions.actions.iter().find_map(TableChange::of)?;
    Some(Error::invalid_clause(
        Some(stmt.span),
        format!(
            "ALTER TABLE with {} does not support IF EXISTS clause",
            change.describe()
        ),
    ))
}

pub(crate) fn refused_view_action(statement: &ast::AlterStatement) -> Option<Error> {
    if statement.kind != ast::AlterKind::View {
        return None;
    }
    statement
        .actions
        .actions
        .iter()
        .find_map(gates::view_action_refusal)
}

impl Analyzer<'_> {
    pub(super) fn resolve_alter(&mut self, stmt: &ast::AlterStatement) -> Result<r::Statement> {
        let object = resolved_object(stmt.kind);
        if let Some(refusal) = refused_if_exists(stmt) {
            return Err(refusal);
        }

        if object == r::AlterObject::ExternalSchema {
            super::namespace::a_dataset_namespace_the_service_cannot_place(&identifier_vector(
                &stmt.name,
            ))?;
        }

        let mut alter = AlterObjectActions {
            object,
            table: self.find_table(&stmt.name),
            table_name: stmt.name.to_sql(),
            name_span: stmt.name.span,
            name_path: identifier_vector(&stmt.name),
            constraints_find_no_table: object == r::AlterObject::MaterializedView
                || object == r::AlterObject::View
                    && !stmt
                        .actions
                        .actions
                        .iter()
                        .any(|action| matches!(action, ast::AlterAction::AlterColumn(_))),
            statement_is_if_exists: stmt.is_if_exists,
            has_drop_column_action: stmt
                .actions
                .actions
                .iter()
                .any(|action| matches!(action, ast::AlterAction::DropColumn { .. })),
            added_primary_key: false,
            renamed_the_table: false,
            has_rename_column: false,
            has_non_rename_column_action: false,
            new_columns: NameSet::default(),
            new_columns_in_order: Vec::new(),
            columns_to_drop: NameSet::default(),
            columns_to_rename: NameSet::default(),
            columns_renamed_from: Vec::new(),
        };

        if object == r::AlterObject::View {
            for action in &stmt.actions.actions {
                alter.refuse_an_action_a_view_lacks(action)?;
            }
            if let Ok(view) = &alter.table
                && stmt
                    .actions
                    .actions
                    .iter()
                    .any(|action| matches!(action, ast::AlterAction::AlterColumn(_)))
            {
                self.read_the_view_named(&stmt.name, &**view)?;
            }
        }
        let mut actions = Vec::with_capacity(stmt.actions.actions.len());
        for action in &stmt.actions.actions {
            alter.refuse_a_rename_column_beside_another_action(action)?;
            actions.push(self.resolve_alter_action(action, &mut alter)?);
        }
        alter.refuse_a_drop_bigquery_fails_internally(&actions)?;

        let name_path = identifier_vector(&stmt.name);
        if object == r::AlterObject::Table
            && let [r::AlterAction::SetOptions { option_list }] = actions.as_mut_slice()
        {
            if alter.table.as_ref().is_ok_and(|table| table.is_temporary()) {
                return Err(Error::product_restriction(
                    None,
                    crate::product::temporary_table::ALTER_TABLE_ON_A_TEMPORARY_TABLE_IS_NOT_SUPPORTED,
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
            alter_action_list: actions,
            is_if_exists: stmt.is_if_exists,
        }))
    }

    fn resolve_alter_action<'a>(
        &mut self,
        action: &'a ast::AlterAction,
        alter: &mut AlterObjectActions<'a>,
    ) -> Result<r::AlterAction> {
        match action {
            ast::AlterAction::SetOptions { options, .. } => Ok(r::AlterAction::SetOptions {
                option_list: self.resolve_options_list(
                    Some(options),
                    Some(match alter.object {
                        r::AlterObject::View => OptionSite::View,
                        r::AlterObject::Schema => OptionSite::Schema,
                        r::AlterObject::Connection => OptionSite::AlterConnection,
                        r::AlterObject::ExternalSchema => OptionSite::AlterExternalSchema,
                        r::AlterObject::MaterializedView => OptionSite::AlterMaterializedView,
                        r::AlterObject::Table | r::AlterObject::Model => {
                            OptionSite::AlterTableSetOptions
                        }
                    }),
                )?,
            }),
            ast::AlterAction::DropConstraint {
                is_if_exists, name, ..
            } => {
                alter.refuse_an_action_only_a_model_lacks(action)?;
                alter.constraint_table()?;
                Ok(r::AlterAction::DropConstraint {
                    is_if_exists: *is_if_exists,
                    name: name.name.clone(),
                })
            }
            ast::AlterAction::DropPrimaryKey { is_if_exists, .. } => {
                alter.refuse_an_action_only_a_model_lacks(action)?;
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
                alter.refuse_an_action_only_a_model_lacks(action)?;
                if matches!(**constraint, ast::TableConstraint::PrimaryKey(_)) {
                    if alter.added_primary_key {
                        return Err(Error::invalid_clause(
                            Some(*span),
                            "ALTER TABLE only supports one ADD PRIMARY KEY action",
                        ));
                    }
                    alter.added_primary_key = true;
                }
                let table = alter.constraint_table()?.cloned();
                if alter.object != r::AlterObject::Table
                    && let ast::TableConstraint::ForeignKey(fk) = &**constraint
                {
                    return Err(Error::constraint_table_not_found(
                        Some(fk.reference.path.span),
                        format!("Table not found: {}", fk.reference.path.to_sql()),
                    )
                    .naming_the_unresolved_object_path(&super::name_strs(&fk.reference.path)));
                }
                let constraint =
                    self.resolve_added_constraint(constraint, table.as_deref(), *span)?;
                Ok(r::AlterAction::AddConstraint(r::AddConstraintAction {
                    is_if_not_exists: *is_if_not_exists,
                    constraint,
                    table,
                }))
            }
            ast::AlterAction::AlterConstraint { kind, span, .. } => {
                Err(Error::feature_not_enabled(
                    Some(*span),
                    match kind {
                        ast::AlterConstraintKind::Enforcement => {
                            "ALTER CONSTRAINT ENFORCED/NOT ENFORCED is not supported"
                        }
                        ast::AlterConstraintKind::SetOptions(_) => {
                            "ALTER CONSTRAINT SET OPTIONS is not supported"
                        }
                    },
                ))
            }
            ast::AlterAction::AddColumn(add) => {
                alter.refuse_an_action_only_a_table_has(action)?;
                self.resolve_add_column(add, alter)
            }
            ast::AlterAction::DropColumn {
                is_if_exists, name, ..
            } => {
                alter.refuse_an_action_only_a_table_has(action)?;
                alter.resolve_drop_column(*is_if_exists, name)
            }
            ast::AlterAction::RenameColumn {
                is_if_exists,
                name,
                new_name,
                ..
            } => {
                alter.refuse_an_action_only_a_table_has(action)?;
                let renamed = alter.resolve_rename_column(*is_if_exists, name, new_name)?;
                self.note_a_refused_altered_field_name(a_refused_renamed_column(&new_name.name));
                Ok(renamed)
            }
            ast::AlterAction::RenameTo { name, span } => {
                alter.refuse_an_action_only_a_table_has(action)?;
                if alter.renamed_the_table {
                    return Err(Error::invalid_clause(
                        Some(*span),
                        "Multiple RENAME TO actions are not supported",
                    ));
                }
                alter.renamed_the_table = true;
                Ok(r::AlterAction::RenameTo {
                    new_path: identifier_vector(name),
                })
            }
            ast::AlterAction::SetCollate { collate, .. } => {
                if !matches!(alter.object, r::AlterObject::Table | r::AlterObject::Schema) {
                    return Err(alter.the_fork_and_upstream_word_the_gate_differently(action));
                }
                Ok(r::AlterAction::SetCollate {
                    collation_name: resolve_default_collation(collate)?,
                })
            }
            ast::AlterAction::AlterColumn(alter_column) => {
                self.resolve_alter_column(alter_column, alter)
            }
            ast::AlterAction::Rebuild { .. }
            | ast::AlterAction::SetAs { .. }
            | ast::AlterAction::SetCondition { .. } => {
                Err(alter.the_fork_and_upstream_word_the_gate_differently(action))
            }
            ast::AlterAction::AddSubEntity(_)
            | ast::AlterAction::AlterSubEntity(_)
            | ast::AlterAction::DropSubEntity { .. } => {
                alter.refuse_an_action_only_a_model_lacks(action)?;
                Err(Error::unsupported(format!(
                    "an ALTER {} sub-entity action (upstream resolves any entity type into \
                     `ResolvedAdd/Alter/DropSubEntityAction`, where the service answers `<type> \
                     is not a supported nested object type` for every type asked so far, and the \
                     set it does support is unmeasured)",
                    alter.object.written(),
                )))
            }
            ast::AlterAction::GrantTo(_)
            | ast::AlterAction::FilterUsing(_)
            | ast::AlterAction::RevokeFrom(_)
            | ast::AlterAction::RestrictTo(_)
            | ast::AlterAction::AddToRestricteeList(_)
            | ast::AlterAction::RemoveFromRestricteeList(_) => unreachable!(
                "only `parser/policy.rs` builds these six, from the action lists of ALTER ROW \
                 ACCESS POLICY and ALTER PRIVILEGE RESTRICTION; `parse_alter_action`, which is \
                 what an ALTER TABLE action list is read by, has no branch that reaches one"
            ),
        }
    }

    fn resolve_added_constraint(
        &mut self,
        constraint: &ast::TableConstraint,
        table: Option<&dyn crate::catalog::Table>,
        span: Span,
    ) -> Result<r::Constraint> {
        match constraint {
            ast::TableConstraint::Check(_) => Err(Error::feature_not_enabled(
                Some(span),
                "CHECK CONSTRAINT is not supported",
            )),
            ast::TableConstraint::PrimaryKey(pk) => {
                let Some(table) = table else {
                    return Err(Error::invalid_clause(
                        Some(span),
                        "A path_expression is required for ADD PRIMARY KEY actions",
                    ));
                };
                let index = ColumnIndex::of_table(table);
                Ok(r::Constraint::PrimaryKey(
                    self.resolve_primary_key_spec(pk, &index)?,
                ))
            }
            ast::TableConstraint::ForeignKey(fk) => {
                let table = table.expect(
                    "only ALTER TABLE resolves an added foreign key, and it refuses IF EXISTS \
                     beside a constraint change, so its table was found",
                );
                let index = ColumnIndex::of_table(table);
                Ok(r::Constraint::ForeignKey(
                    self.resolve_foreign_key_table_constraint(fk, &index)?,
                ))
            }
        }
    }
}

struct AlterObjectActions<'a> {
    object: r::AlterObject,
    table: Result<CatalogTable>,
    table_name: String,
    name_span: Span,
    name_path: Vec<String>,
    constraints_find_no_table: bool,
    statement_is_if_exists: bool,
    has_drop_column_action: bool,
    added_primary_key: bool,
    renamed_the_table: bool,
    has_rename_column: bool,
    has_non_rename_column_action: bool,
    new_columns: NameSet<'a>,
    new_columns_in_order: Vec<&'a str>,
    columns_to_drop: NameSet<'a>,
    columns_to_rename: NameSet<'a>,
    columns_renamed_from: Vec<(String, String)>,
}

#[derive(Clone, Copy)]
enum TableChange {
    Constraint,
    Schema,
}

impl TableChange {
    fn of(action: &ast::AlterAction) -> Option<TableChange> {
        match action {
            ast::AlterAction::AddConstraint { .. }
            | ast::AlterAction::DropConstraint { .. }
            | ast::AlterAction::DropPrimaryKey { .. } => Some(TableChange::Constraint),
            ast::AlterAction::AddColumn(_)
            | ast::AlterAction::DropColumn { .. }
            | ast::AlterAction::RenameColumn { .. } => Some(TableChange::Schema),
            ast::AlterAction::AlterColumn(a) => {
                matches!(a.kind, ast::AlterColumnKind::SetDataType(_))
                    .then_some(TableChange::Schema)
            }
            ast::AlterAction::SetOptions { .. }
            | ast::AlterAction::SetCollate { .. }
            | ast::AlterAction::SetAs { .. }
            | ast::AlterAction::SetCondition { .. }
            | ast::AlterAction::AlterConstraint { .. }
            | ast::AlterAction::RenameTo { .. }
            | ast::AlterAction::Rebuild { .. }
            | ast::AlterAction::GrantTo(_)
            | ast::AlterAction::FilterUsing(_)
            | ast::AlterAction::RevokeFrom(_)
            | ast::AlterAction::RestrictTo(_)
            | ast::AlterAction::AddToRestricteeList(_)
            | ast::AlterAction::RemoveFromRestricteeList(_)
            | ast::AlterAction::AddSubEntity(_)
            | ast::AlterAction::AlterSubEntity(_)
            | ast::AlterAction::DropSubEntity { .. } => None,
        }
    }

    fn describe(self) -> &'static str {
        match self {
            TableChange::Constraint => "constraint changes",
            TableChange::Schema => "schema changes",
        }
    }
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
                "`resolve` answers these three with `Statement not supported: {}`, the sentence \
                 the service itself raises, before ever reaching the resolver",
                kind.node_name(),
            )
        }
    }
}
