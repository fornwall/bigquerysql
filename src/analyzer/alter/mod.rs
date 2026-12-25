mod columns;

use super::ddl::{ColumnIndex, identifier_vector, resolve_default_collation};
use super::{Analyzer, NamedColumn};
use crate::ascii::EqIgnoreCase as _;
use crate::ascii::NameSet;
use crate::ast;
use crate::bigquery::ddl_option::OptionTarget;
use crate::bigquery::deferred_errors::Before;
use crate::bigquery::field_name::renamed_column_error;
use crate::bigquery::option_setting::option_of_unpartitioned_table;
use crate::error::{AnalysisKind, Error, Result, Span};
use crate::resolved as r;
use std::borrow::Cow;
use std::sync::Arc;

type CatalogTable = Arc<dyn crate::catalog::Table>;

/// The column of `table` named `name`, compared without case.
fn column_named<'t>(table: &'t CatalogTable, name: &str) -> Option<&'t crate::catalog::Column> {
    table
        .columns
        .iter()
        .find(|column| column.name.eq_ignore_case(name))
}

/// The error BigQuery reports before it checks any name in `stmt`.
pub(crate) fn statement_error(stmt: &ast::AlterStatement) -> Option<Error> {
    let mut actions = stmt.actions.iter();
    actions
        .find_map(|action| unsupported_action(stmt.object, action))
        .or_else(|| if_exists_error(stmt))
}

/// The options that the actions of `stmt` set, unless BigQuery refuses one of the actions first.
pub(super) fn option_lists(
    stmt: &ast::AlterStatement,
) -> Vec<(OptionTarget, &[ast::OptionsEntry])> {
    let object = stmt.object;
    let mut actions = stmt.actions.iter();
    if actions.any(|action| unsupported_action(object, action).is_some()) {
        return Vec::new();
    }
    let lists = stmt.actions.iter().filter_map(|action| match action {
        ast::AlterAction::SetOptions { options, .. } => {
            Some((OptionTarget::altered(object), &**options))
        }
        _ => None,
    });
    lists.collect()
}

fn if_exists_error(stmt: &ast::AlterStatement) -> Option<Error> {
    if stmt.object != ast::AlterObject::Table || !stmt.is_if_exists {
        return None;
    }
    let changes = stmt.actions.iter().find_map(|action| match action {
        ast::AlterAction::AddConstraint { .. }
        | ast::AlterAction::DropConstraint { .. }
        | ast::AlterAction::DropPrimaryKey { .. } => Some("constraint changes"),
        ast::AlterAction::AddColumn(_)
        | ast::AlterAction::DropColumn { .. }
        | ast::AlterAction::RenameColumn { .. } => Some("schema changes"),
        ast::AlterAction::AlterColumn(column) => {
            matches!(column.kind, ast::AlterColumnKind::SetDataType(_)).then_some("schema changes")
        }
        _ => None,
    })?;
    Some(invalid!(
        stmt.span,
        "ALTER TABLE with {changes} does not support IF EXISTS clause"
    ))
}

/// The error for an action that BigQuery does not support for the altered kind of object.
fn unsupported_action(object: ast::AlterObject, action: &ast::AlterAction) -> Option<Error> {
    use ast::AlterObject as O;
    let is_supported = match action {
        ast::AlterAction::Rebuild { .. }
        | ast::AlterAction::AddStoredColumn { .. }
        | ast::AlterAction::DropStoredColumn { .. } => false,
        ast::AlterAction::AddColumn(_)
        | ast::AlterAction::DropColumn { .. }
        | ast::AlterAction::RenameColumn { .. }
        | ast::AlterAction::RenameTo { .. } => object == O::Table,
        ast::AlterAction::SetCollate { .. } => matches!(object, O::Table | O::Schema),
        ast::AlterAction::AlterColumn(column) => match column.kind {
            ast::AlterColumnKind::SetOptions(_) => {
                matches!(object, O::Table | O::View | O::MaterializedView)
            }
            _ => object == O::Table,
        },
        _ => true,
    };
    unsupported_action_error(action, object.sql(), is_supported)
}

/// The error for an action of `ALTER {object}`, unless it `is_supported`.
pub(super) fn unsupported_action_error(
    action: &ast::AlterAction,
    object: &str,
    is_supported: bool,
) -> Option<Error> {
    let name = match action {
        ast::AlterAction::RenameColumn { .. } => "ALTER COLUMN RENAME COLUMN".into(),
        ast::AlterAction::AddColumn(_) if object == "VECTOR INDEX" => "ADD COLUMN OPTIONS".into(),
        _ => action_name(action),
    };
    let message = match action {
        ast::AlterAction::SetAs { .. } | ast::AlterAction::AlterConstraint { .. } => {
            format!("ALTER {object} {name} is not supported")
        }
        _ if is_supported => return None,
        _ => format!("{name} not supported in ALTER {object}"),
    };
    Some(invalid!(action.span(), "{message}"))
}

impl Analyzer<'_> {
    pub(super) fn resolve_alter(&mut self, stmt: &ast::AlterStatement) -> Result<r::Statement> {
        let object = stmt.object;
        if let Some(error) = statement_error(stmt) {
            return Err(error);
        }
        let name_path = identifier_vector(&stmt.name);

        let actions = &stmt.actions;
        let mut alter = Alter {
            stmt,
            object,
            table: self.find_table(&stmt.name),
            earlier_actions: &[],
            renamed_columns: NameSet::default(),
            new_column_names: Vec::new(),
            added_columns: Vec::new(),
        };
        if object == ast::AlterObject::View
            && let Ok(view) = &alter.table
            && alter.alters_a_column()
        {
            self.read_view_body(&stmt.name, &**view)?;
        }
        let mut alter_action_list = Vec::with_capacity(actions.len());
        for (index, action) in actions.iter().enumerate() {
            alter.earlier_actions = &actions[..index];
            alter.reject_rename_column_beside_other_action(action)?;
            let resolved = match action {
                ast::AlterAction::AddSubEntity(_)
                | ast::AlterAction::AlterSubEntity(_)
                | ast::AlterAction::DropSubEntity { .. }
                    if object != ast::AlterObject::Model =>
                {
                    self.resolve_replica_action(action, object)?
                }
                _ => Some(self.resolve_alter_action(action, &mut alter)?),
            };
            alter_action_list.extend(resolved);
        }
        alter.reject_drop_with_unknown_result()?;

        if object == ast::AlterObject::Table
            && let [r::AlterAction::SetOptions { option_list }] = alter_action_list.as_mut_slice()
        {
            if alter.table.as_ref().is_ok_and(|table| table.is_temporary) {
                reject!("ALTER TABLE on temporary tables is not supported");
            }
            if let Ok(table) = &alter.table
                && table.partitioning.is_none()
            {
                let options = option_list.iter().rev();
                self.deferred_errors.defer(
                    Before::Names,
                    option_of_unpartitioned_table(options, &table.name),
                );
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
            ast::AlterAction::AddConstraint { .. }
            | ast::AlterAction::DropConstraint { .. }
            | ast::AlterAction::DropPrimaryKey { .. }
            | ast::AlterAction::AddSubEntity(_)
            | ast::AlterAction::AlterSubEntity(_)
            | ast::AlterAction::DropSubEntity { .. }
                if alter.object == ast::AlterObject::Model =>
            {
                Err(invalid!(
                    action.span(),
                    "ALTER MODEL does not support {}",
                    action_name(action)
                ))
            }

            ast::AlterAction::SetOptions { options, .. } => {
                let target = OptionTarget::altered(alter.object);
                Ok(r::AlterAction::SetOptions {
                    option_list: self.resolve_altered_options(options, target)?,
                })
            }
            ast::AlterAction::DropConstraint {
                is_if_exists, name, ..
            } => {
                alter.constraint_table()?;
                Ok(r::AlterAction::DropConstraint {
                    is_if_exists: *is_if_exists,
                    name: name.name.to_string(),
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
                    reject!(
                        *span,
                        "ALTER TABLE only supports one ADD PRIMARY KEY action"
                    );
                }
                let table = alter.constraint_table()?.cloned();
                if alter.object != ast::AlterObject::Table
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
                self.defer_field_name_error(renamed_column_error(&new_name.name));
                Ok(renamed)
            }
            ast::AlterAction::RenameTo { name, span } => {
                if alter
                    .earlier_actions
                    .iter()
                    .any(|earlier| matches!(earlier, ast::AlterAction::RenameTo { .. }))
                {
                    reject!(*span, "Multiple RENAME TO actions are not supported");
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
            | ast::AlterAction::DropSubEntity { .. } => {
                unreachable!("`resolve_replica_action` resolves it")
            }
            ast::AlterAction::Rebuild { .. }
            | ast::AlterAction::AddStoredColumn { .. }
            | ast::AlterAction::DropStoredColumn { .. }
            | ast::AlterAction::SetAs { .. }
            | ast::AlterAction::AlterConstraint { .. } => {
                unreachable!("`unsupported_action` has an error for it")
            }
            ast::AlterAction::SetCondition { .. } => {
                unreachable!("only ALTER DATA_POLICY parses this action")
            }
        }
    }

    /// Resolves an action on a replica, unless BigQuery refuses it once it has analyzed the
    /// other actions: it alters no replica, and only a schema has one.
    fn resolve_replica_action(
        &mut self,
        action: &ast::AlterAction,
        object: ast::AlterObject,
    ) -> Result<Option<r::AlterAction>> {
        let target = match object {
            ast::AlterObject::Schema => OptionTarget::Replica,
            _ => OptionTarget::UnsupportedReplica,
        };
        let mut refusal_for_a_schema = None;
        let (resolved, name) = match action {
            ast::AlterAction::AddSubEntity(add) => {
                let added = r::AlterAction::AddReplica {
                    is_if_not_exists: add.is_if_not_exists,
                    name: add.name.name.to_string(),
                    option_list: self.resolve_options_list(add.options.as_ref(), Some(target))?,
                };
                (Some(added), "AddSubEntityAction")
            }
            ast::AlterAction::DropSubEntity {
                is_if_exists, name, ..
            } => {
                let dropped = r::AlterAction::DropReplica {
                    is_if_exists: *is_if_exists,
                    name: name.name.to_string(),
                };
                (Some(dropped), "DropSubEntityAction")
            }
            ast::AlterAction::AlterSubEntity(alter) => {
                let ast::AlterAction::SetOptions { options, .. } = &*alter.action else {
                    let (span, name) = (alter.action.span(), action_name(&alter.action));
                    reject!(span, "ALTER REPLICA does not support {name}");
                };
                let options = self.resolve_altered_options(options, target)?;
                let mut names = options.iter().map(|option| &option.name);
                refusal_for_a_schema = Some(if names.any(|name| name.eq_ignore_case("location")) {
                    "REPLICA OPTION 'location' cannot be set for ALTER REPLICA."
                } else {
                    "ALTER REPLICA is not valid syntax"
                });
                (None, "AlterSubEntityAction")
            }
            _ => unreachable!("the caller passes an action on a replica"),
        };
        let refusal = match object {
            ast::AlterObject::Schema => refusal_for_a_schema.map(Cow::Borrowed),
            // `mixed_actions` refuses it.
            ast::AlterObject::Connection => None,
            // BigQuery reports an internal error for a statement with no other action.
            ast::AlterObject::ExternalSchema => {
                Some("ALTER EXTERNAL SCHEMA supports only one SET OPTIONS action".into())
            }
            _ => Some(format!("ALTER {} does not support {name}", object.sql()).into()),
        };
        let before = match object {
            ast::AlterObject::Schema => Before::Names,
            _ => Before::Rules,
        };
        self.deferred_errors
            .defer(before, refusal.map(|refusal| invalid!("{refusal}")));
        Ok(resolved)
    }

    fn resolve_added_constraint(
        &mut self,
        constraint: &ast::TableConstraint,
        table: Option<&dyn crate::catalog::Table>,
        span: Span,
    ) -> Result<r::Constraint> {
        match (constraint, table.map(ColumnIndex::of_table)) {
            (ast::TableConstraint::Check(_), _) => {
                Err(invalid!(span, "CHECK CONSTRAINT is not supported"))
            }
            (ast::TableConstraint::PrimaryKey(_), None) => Err(invalid!(
                span,
                "A path_expression is required for ADD PRIMARY KEY actions"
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
    object: ast::AlterObject,
    table: Result<CatalogTable>,
    /// The actions ahead of the one being resolved.
    earlier_actions: &'a [ast::AlterAction],
    /// The table's columns that earlier actions renamed, by their names in the catalog.
    renamed_columns: NameSet<'a>,
    /// The present names of the columns that earlier actions renamed.
    new_column_names: Vec<&'a str>,
    /// The columns that earlier actions add.
    added_columns: Vec<NamedColumn>,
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
        let mut actions = self.stmt.actions.iter();
        actions.any(|action| matches!(action, ast::AlterAction::AlterColumn(_)))
    }

    /// Whether BigQuery finds no table for the statement's constraint actions, as it does for
    /// a view unless the statement also alters a column.
    fn hides_table_from_constraints(&self) -> bool {
        self.object == ast::AlterObject::MaterializedView
            || self.object == ast::AlterObject::View && !self.alters_a_column()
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
        let actions = &self.stmt.actions;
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
                "a constraint dropped by ALTER {} IF EXISTS beside no ALTER COLUMN or SET OPTIONS \
                 action (real BigQuery answers internal error 80038528)",
                self.object.sql()
            )));
        }
        Ok(())
    }

    fn reject_rename_column_beside_other_action(&self, action: &ast::AlterAction) -> Result<()> {
        let renames = |action| matches!(action, &ast::AlterAction::RenameColumn { .. });
        let Some(first) = self.earlier_actions.first() else {
            return Ok(());
        };
        if self.object != ast::AlterObject::Table || renames(first) == renames(action) {
            return Ok(());
        }
        let other = if renames(action) {
            "other alter actions"
        } else {
            "RENAME COLUMN"
        };
        Err(invalid!(
            action.span(),
            "ALTER TABLE does not support combining {} with {other}",
            action_name(action)
        ))
    }
}

fn is_primary_key(constraint: &ast::TableConstraint) -> bool {
    matches!(constraint, ast::TableConstraint::PrimaryKey(_))
}

fn constraint_table_not_found(name: &ast::PathExpression) -> Error {
    Error::analysis_of(
        AnalysisKind::ConstraintTableNotFound,
        name.span,
        format!("Table not found: {}", name.to_sql()),
    )
    .with_object_path(name.name_strs())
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
        ast::AlterAction::AddStoredColumn { .. } => "ADD STORED COLUMN",
        ast::AlterAction::DropStoredColumn { .. } => "DROP STORED COLUMN",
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
