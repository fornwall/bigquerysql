use super::{create_mode_of, identifier_vector, is_temp};
use crate::analyzer::Analyzer;
use crate::analyzer::scope::Scope;
use crate::ast;
use crate::bigquery::DdlVerb;
use crate::bigquery::entity::{AlterActions, Entity};
use crate::error::{Error, Result};
use crate::resolved as r;
use crate::types::Type;

fn entity_of(entity_type: &ast::Identifier) -> &'static Entity {
    Entity::of(&entity_type.name).expect("the parser accepts only the names of known entities")
}

fn reject_entity_alter_action(entity: &Entity, action: &ast::AlterAction) -> Result<()> {
    let alter_actions = entity.alter_actions;
    let allowed = match action {
        ast::AlterAction::SetOptions { .. } => alter_actions != AlterActions::OnlySetAs,
        ast::AlterAction::SetAs { .. } => matches!(
            alter_actions,
            AlterActions::OnlySetAs | AlterActions::SetOptionsOrSetAs
        ),
        ast::AlterAction::SetCondition { .. } => alter_actions == AlterActions::DataPolicy,
        _ => false,
    };
    if allowed {
        return Ok(());
    }
    let restriction = match alter_actions {
        AlterActions::OnlySetOptions => "only supports SET OPTIONS operation".to_string(),
        AlterActions::OnlySetAs => "only supports SET AS operation".to_string(),
        AlterActions::SetOptionsOrSetAs
        | AlterActions::DataPolicy
        | AlterActions::ExactlyOneSetOptions => format!(
            "does not support {}",
            crate::analyzer::alter::action_name(action)
        ),
    };
    Err(invalid!(
        action.span(),
        "ALTER {} {restriction}",
        entity.sql
    ))
}

impl Analyzer<'_> {
    pub(crate) fn resolve_create_entity(
        &mut self,
        stmt: &ast::CreateEntityStatement,
    ) -> Result<r::Statement> {
        let entity = entity_of(&stmt.entity_type);
        entity.check_statement(DdlVerb::Create, stmt.span)?;
        let statement = format!("CREATE {}", stmt.entity_type.name);
        let create_mode = create_mode_of!(stmt, &statement)?;
        if is_temp(stmt.span, stmt.scope, &statement)? {
            reject!(
                stmt.span,
                "CREATE TEMP {} is not supported",
                stmt.entity_type.name
            );
        }
        let (entity_body_json, entity_body_text) = match &stmt.body {
            Some(body) => self.resolve_entity_body(body)?,
            None => (None, None),
        };
        Ok(r::Statement::CreateEntity(r::CreateEntityStmt {
            hint_list: Vec::new(),
            name_path: identifier_vector(&stmt.name),
            create_mode,
            entity_type: stmt.entity_type.name.to_string(),
            entity_body_json,
            entity_body_text,
            option_list: self.resolve_options_list(
                stmt.options.as_ref(),
                entity.option_target(DdlVerb::Create),
            )?,
            condition: match &stmt.with_condition {
                Some(clause) => Some(self.resolve_data_policy_condition(
                    &clause.condition,
                    "WITH CONDITION",
                    "Query parameters cannot be used inside WITH CONDITION expression of CREATE \
                     DATA_POLICY statement",
                )?),
                None => None,
            },
        }))
    }

    fn resolve_entity_body(
        &mut self,
        body: &ast::Expr,
    ) -> Result<(Option<String>, Option<String>)> {
        match self.resolve_expr(body, &Scope::default())? {
            r::Expr::Literal {
                value: r::Value::Json(json),
                ..
            } => Ok((Some(json), None)),
            r::Expr::Literal {
                value: r::Value::String(text),
                ..
            } => Ok((None, Some(text))),
            _ => unreachable!("an entity body is a JSON or string literal"),
        }
    }

    /// The condition under which a data policy applies, which sees functions but no table.
    fn resolve_data_policy_condition(
        &mut self,
        condition: &ast::Expr,
        clause: &'static str,
        query_parameter_error: &'static str,
    ) -> Result<r::Expr> {
        let resolved = self.enclosed(
            |enclosing| {
                enclosing.finds_no_table = true;
                enclosing.query_parameter_error = Some(query_parameter_error);
            },
            |analyzer| analyzer.resolve_expr_in(clause, condition, &Scope::default()),
        )?;
        if *resolved.ty() != Type::Bool {
            reject!(
                condition.span(),
                "{clause} expression must be a boolean expression"
            );
        }
        Ok(resolved)
    }

    pub(crate) fn resolve_alter_entity(
        &mut self,
        stmt: &ast::AlterEntityStatement,
    ) -> Result<r::Statement> {
        let entity = entity_of(&stmt.entity_type);
        let actions = &stmt.actions;
        if entity.alter_actions == AlterActions::ExactlyOneSetOptions
            && !matches!(actions[..], [ast::AlterAction::SetOptions { .. }])
        {
            reject!(
                stmt.span,
                "ALTER {} statements accept and require exactly one action which must be SET \
                 OPTIONS. A single SET OPTIONS action may contain multiple comma-delimited option \
                 assignments.",
                entity.sql
            );
        }
        if stmt.name.is_none() && entity.alter_requires_name() {
            reject!(
                stmt.actions.span,
                "ALTER {} statements require a path expression.",
                entity.sql
            );
        }
        for action in actions {
            reject_entity_alter_action(entity, action)?;
        }
        entity.check_statement(DdlVerb::Alter, stmt.span)?;
        let alter_action_list = actions
            .iter()
            .map(|action| match action {
                ast::AlterAction::SetOptions { options, .. } => Ok(r::AlterAction::SetOptions {
                    option_list: self.resolve_options_list(
                        Some(options),
                        entity.option_target(DdlVerb::Alter),
                    )?,
                }),
                ast::AlterAction::SetCondition { condition, .. } => {
                    Ok(r::AlterAction::SetCondition {
                        condition: self.resolve_data_policy_condition(
                            condition,
                            "SET CONDITION",
                            "Query parameters cannot be used inside SET CONDITION expression of \
                             ALTER DATA_POLICY statement",
                        )?,
                    })
                }
                ast::AlterAction::SetAs { .. } => Err(Error::unsupported(format!(
                    "the SET AS body of ALTER {} (BigQuery resolves it, and bigquerysql models no \
                     generic entity body on an alter action)",
                    entity.sql
                ))),
                _ => unreachable!("`reject_entity_alter_action` allows no other action"),
            })
            .collect::<Result<_>>()?;
        Ok(r::Statement::AlterEntity(r::AlterEntityStmt {
            hint_list: Vec::new(),
            name_path: stmt.name.as_ref().map_or_default(identifier_vector),
            alter_action_list,
            entity_type: stmt.entity_type.name.to_string(),
            is_if_exists: stmt.is_if_exists,
        }))
    }

    pub(crate) fn resolve_drop_entity(
        &mut self,
        stmt: &ast::DropEntityStatement,
    ) -> Result<r::Statement> {
        let entity = entity_of(&stmt.entity_type);
        entity.check_statement(DdlVerb::Drop, stmt.span)?;
        Ok(r::Statement::Drop(r::DropStmt {
            hint_list: Vec::new(),
            object_type: stmt.entity_type.name.to_string(),
            is_if_exists: stmt.is_if_exists,
            name_path: identifier_vector(&stmt.name),
            drop_mode: ast::DropMode::Unspecified,
        }))
    }
}
