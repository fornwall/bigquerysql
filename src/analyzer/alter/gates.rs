use super::{AlterObjectActions, CatalogTable};
use crate::ast;
use crate::error::{Error, Result, Span};
use crate::resolved as r;

pub(super) fn column_not_found(at: Span, name: &str) -> Error {
    Error::name_not_found(Some(at), format!("Column not found: {name}"))
}

impl AlterObjectActions<'_> {
    pub(super) fn table_or_none(&self) -> Result<Option<&CatalogTable>> {
        match &self.table {
            Ok(table) => Ok(Some(table)),
            Err(_) if self.statement_is_if_exists => Ok(None),
            Err(e) => Err(e.clone()),
        }
    }

    pub(super) fn constraint_table(&self) -> Result<Option<&CatalogTable>> {
        if !self.constraints_find_no_table {
            return self.table_or_none();
        }
        if self.statement_is_if_exists {
            return Ok(None);
        }
        Err(Error::constraint_table_not_found(
            Some(self.name_span),
            format!("Table not found: {}", self.table_name),
        )
        .naming_the_unresolved_object_path(
            &self
                .name_path
                .iter()
                .map(String::as_str)
                .collect::<Vec<_>>(),
        ))
    }

    pub(super) fn refuse_a_drop_bigquery_fails_internally(
        &self,
        actions: &[r::AlterAction],
    ) -> Result<()> {
        let drops_a_constraint = actions.iter().any(|action| {
            matches!(
                action,
                r::AlterAction::DropConstraint { .. } | r::AlterAction::DropPrimaryKey { .. }
            )
        });
        let sets_options = actions
            .iter()
            .any(|action| matches!(action, r::AlterAction::SetOptions { .. }));
        if self.constraints_find_no_table
            && self.statement_is_if_exists
            && drops_a_constraint
            && !sets_options
        {
            return Err(Error::unsupported(format!(
                "a constraint dropped by ALTER {} IF EXISTS beside no ALTER COLUMN or SET \
                 OPTIONS action (real BigQuery answers internal error 80038528)",
                self.object.written()
            )));
        }
        Ok(())
    }

    pub(super) fn refuse_an_action_a_view_lacks(&self, action: &ast::AlterAction) -> Result<()> {
        if let Some(error) = view_action_refusal(action) {
            return Err(error);
        }
        match action {
            ast::AlterAction::AlterConstraint { span, .. } => Err(Error::feature_not_enabled(
                Some(*span),
                format!(
                    "ALTER VIEW {} is not supported",
                    written_alter_action(action)
                ),
            )),
            ast::AlterAction::AlterColumn(column) => {
                self.refuse_a_column_action_the_object_or_bigquery_lacks(column)
            }
            ast::AlterAction::AddColumn(_)
            | ast::AlterAction::DropColumn { .. }
            | ast::AlterAction::RenameColumn { .. }
            | ast::AlterAction::RenameTo { .. }
            | ast::AlterAction::SetCollate { .. }
            | ast::AlterAction::Rebuild { .. }
            | ast::AlterAction::SetAs { .. } => {
                Err(self.the_fork_and_upstream_word_the_gate_differently(action))
            }
            ast::AlterAction::SetOptions { .. }
            | ast::AlterAction::AddConstraint { .. }
            | ast::AlterAction::DropConstraint { .. }
            | ast::AlterAction::DropPrimaryKey { .. }
            | ast::AlterAction::GrantTo(_)
            | ast::AlterAction::FilterUsing(_)
            | ast::AlterAction::RevokeFrom(_)
            | ast::AlterAction::RestrictTo(_)
            | ast::AlterAction::AddToRestricteeList(_)
            | ast::AlterAction::RemoveFromRestricteeList(_)
            | ast::AlterAction::AddSubEntity(_)
            | ast::AlterAction::AlterSubEntity(_)
            | ast::AlterAction::SetCondition { .. }
            | ast::AlterAction::DropSubEntity { .. } => Ok(()),
        }
    }

    pub(super) fn refuse_an_action_only_a_table_has(
        &self,
        action: &ast::AlterAction,
    ) -> Result<()> {
        match self.object {
            r::AlterObject::Table => Ok(()),
            _ => Err(self.the_fork_and_upstream_word_the_gate_differently(action)),
        }
    }

    pub(super) fn refuse_an_action_only_a_model_lacks(
        &self,
        action: &ast::AlterAction,
    ) -> Result<()> {
        match self.object {
            r::AlterObject::Model => Err(Error::invalid_clause(
                Some(action.span()),
                format!(
                    "ALTER MODEL does not support {}",
                    written_alter_action(action)
                ),
            )),
            _ => Ok(()),
        }
    }

    pub(super) fn refuse_a_column_action_the_object_or_bigquery_lacks(
        &self,
        action: &ast::AlterColumnAction,
    ) -> Result<()> {
        match (self.object, &action.kind) {
            (r::AlterObject::Table, kind) => {
                refuse_a_table_column_action_bigquery_lacks(kind, action.span)
            }
            (r::AlterObject::View, ast::AlterColumnKind::SetOptions(_)) => Ok(()),
            (r::AlterObject::MaterializedView, ast::AlterColumnKind::SetOptions(_)) => {
                Err(Error::feature_not_enabled(
                    Some(action.span),
                    "ALTER MATERIALIZED VIEW does not support ALTER COLUMN SET OPTIONS",
                ))
            }
            _ => Err(a_gate_upstream_and_real_bigquery_word_differently(
                self.object,
                written_alter_column_action(&action.kind),
            )),
        }
    }

    pub(super) fn the_fork_and_upstream_word_the_gate_differently(
        &self,
        action: &ast::AlterAction,
    ) -> Error {
        a_gate_upstream_and_real_bigquery_word_differently(
            self.object,
            &written_alter_action(action),
        )
    }

    pub(super) fn refuse_a_rename_column_beside_another_action(
        &mut self,
        action: &ast::AlterAction,
    ) -> Result<()> {
        if self.object != r::AlterObject::Table {
            return Ok(());
        }
        let is_rename_column = matches!(action, ast::AlterAction::RenameColumn { .. });
        let refusal = match (is_rename_column, self.has_rename_column) {
            (true, _) if self.has_non_rename_column_action => Some(format!(
                "ALTER TABLE does not support combining {} with other alter actions",
                written_alter_action(action)
            )),
            (false, true) => Some(format!(
                "ALTER TABLE does not support combining {} with RENAME COLUMN",
                written_alter_action(action)
            )),
            _ => None,
        };
        if let Some(refusal) = refusal {
            return Err(Error::invalid_clause(Some(action.span()), refusal));
        }
        if is_rename_column {
            self.has_rename_column = true;
        } else {
            self.has_non_rename_column_action = true;
        }
        Ok(())
    }

    pub(super) fn refuse_a_missing_or_pseudo_column(
        &self,
        action: &ast::AlterColumnAction,
        pseudo_column_refusal: impl FnOnce(&str) -> String,
    ) -> Result<()> {
        self.refuse_a_missing_or_pseudo_column_named(
            &action.name,
            action.is_if_exists,
            |name| column_not_found(action.name.span, name),
            pseudo_column_refusal,
        )
    }

    pub(super) fn refuse_a_missing_or_pseudo_column_named(
        &self,
        name: &ast::Identifier,
        is_if_exists: bool,
        missing: impl FnOnce(&str) -> Error,
        pseudo_column_refusal: impl FnOnce(&str) -> String,
    ) -> Result<()> {
        let Some(table) = self.table_or_none()? else {
            return Ok(());
        };
        match table
            .columns()
            .iter()
            .find(|c| c.name.eq_ignore_ascii_case(&name.name))
        {
            None if !is_if_exists => Err(missing(&name.name)),
            Some(column) if column.is_pseudo_column() => Err(Error::invalid_clause(
                Some(name.span),
                pseudo_column_refusal(&name.name),
            )),
            _ => Ok(()),
        }
    }
}

fn a_gate_upstream_and_real_bigquery_word_differently(
    object: r::AlterObject,
    written: &str,
) -> Error {
    let object = object.written();
    Error::unsupported(format!(
        "`ALTER {object} ... {written}` (upstream refuses it as `ALTER {object} does not support \
         {written}`, where the service refuses it in a sentence of its own, so neither sentence \
         can be raised without contradicting the other)"
    ))
}

fn refuse_a_table_column_action_bigquery_lacks(
    kind: &ast::AlterColumnKind,
    span: Span,
) -> Result<()> {
    match kind {
        ast::AlterColumnKind::SetGenerated(_) => Err(Error::feature_not_enabled(
            Some(span),
            "ALTER TABLE does not support ALTER COLUMN SET GENERATED",
        )),
        ast::AlterColumnKind::SetDataType(_)
        | ast::AlterColumnKind::SetDefault(_)
        | ast::AlterColumnKind::DropDefault
        | ast::AlterColumnKind::SetOptions(_)
        | ast::AlterColumnKind::DropGenerated
        | ast::AlterColumnKind::DropNotNull => Ok(()),
    }
}

fn written_alter_column_action(kind: &ast::AlterColumnKind) -> &'static str {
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

pub(in crate::analyzer) fn written_alter_action(action: &ast::AlterAction) -> String {
    let written = match action {
        ast::AlterAction::SetOptions { .. } => "SET OPTIONS",
        ast::AlterAction::SetCollate { .. } => "SET DEFAULT COLLATE",
        ast::AlterAction::SetAs { .. } => "SET AS",
        ast::AlterAction::SetCondition { .. } => "SET CONDITION",
        ast::AlterAction::AddColumn(_) => "ADD COLUMN",
        ast::AlterAction::DropColumn { .. } => "DROP COLUMN",
        ast::AlterAction::RenameColumn { .. } => "RENAME COLUMN",
        ast::AlterAction::AlterColumn(a) => written_alter_column_action(&a.kind),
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
        ast::AlterAction::AddSubEntity(a) => return format!("ADD {}", a.entity_type.name),
        ast::AlterAction::AlterSubEntity(a) => return format!("ALTER {}", a.entity_type.name),
        ast::AlterAction::DropSubEntity { entity_type, .. } => {
            return format!("DROP {}", entity_type.name);
        }
    };
    written.to_string()
}

pub(super) fn view_action_refusal(action: &ast::AlterAction) -> Option<Error> {
    let written = match action {
        ast::AlterAction::AddColumn(_) => "ADD COLUMN",
        ast::AlterAction::DropColumn { .. } => "DROP COLUMN",
        ast::AlterAction::RenameTo { .. } => "RENAME TO",
        ast::AlterAction::RenameColumn { .. } => "ALTER COLUMN RENAME COLUMN",
        ast::AlterAction::SetCollate { .. } => "SET DEFAULT COLLATE",
        ast::AlterAction::AlterColumn(column) => match &column.kind {
            ast::AlterColumnKind::SetDataType(_)
            | ast::AlterColumnKind::SetDefault(_)
            | ast::AlterColumnKind::DropDefault
            | ast::AlterColumnKind::DropNotNull
            | ast::AlterColumnKind::DropGenerated => written_alter_column_action(&column.kind),
            ast::AlterColumnKind::SetGenerated(_) | ast::AlterColumnKind::SetOptions(_) => {
                return None;
            }
        },
        _ => return None,
    };
    Some(Error::feature_not_enabled(
        Some(action.span()),
        format!("{written} not supported in ALTER VIEW"),
    ))
}
