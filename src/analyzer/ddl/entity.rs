use super::{create_mode, create_scope, identifier_vector};
use crate::analyzer::Analyzer;
use crate::analyzer::scope::Scope;
use crate::ast;
use crate::bigquery::entity::{AlterActions, Entity};
use crate::bigquery::{DdlVerb, VerbRejection};
use crate::error::{Error, Result, Span};
use crate::resolved as r;

fn entity_of(written: &ast::Identifier) -> Entity {
    match Entity::of(&written.name) {
        Some(entity) => entity,
        None => unreachable!(
            "`parser::entity` accepts only the names `bigquery::entity::Entity::of` knows"
        ),
    }
}

fn reject_entity_verb(entity: Entity, verb: DdlVerb, span: Span) -> Result<()> {
    match entity.verb_rejection(verb) {
        Some(VerbRejection::Positioned(message)) => {
            Err(Error::product_restriction(Some(span), message))
        }
        Some(VerbRejection::Unpositioned(_)) | None => Ok(()),
    }
}

fn reject_entity_feature(entity: Entity, verb: DdlVerb) -> Result<()> {
    match entity.feature_rejection(verb) {
        Some(sentence) => Err(Error::product_restriction(None, sentence)),
        None => Ok(()),
    }
}

fn reject_temporary_entity(stmt: &ast::CreateEntityStatement) -> Result<()> {
    if stmt.scope != ast::CreateScope::Temporary {
        return Ok(());
    }
    Err(Error::feature_not_enabled(
        Some(stmt.span),
        format!("CREATE TEMP {} is not supported", stmt.entity_type.name),
    ))
}

fn reject_entity_alter_action(entity: Entity, action: &ast::AlterAction) -> Result<()> {
    let alter_actions = entity.alter_actions();
    let allowed = match action {
        ast::AlterAction::SetOptions { .. } => alter_actions != AlterActions::OnlySetAs,
        ast::AlterAction::SetAs { .. } => matches!(
            alter_actions,
            AlterActions::OnlySetAs | AlterActions::SetOptionsOrSetAs
        ),
        _ => false,
    };
    if allowed {
        return Ok(());
    }
    let restriction = match alter_actions {
        AlterActions::OnlySetOptions => "only supports SET OPTIONS operation".to_string(),
        AlterActions::OnlySetAs => "only supports SET AS operation".to_string(),
        AlterActions::SetOptionsOrSetAs
        | AlterActions::OwnGrammar
        | AlterActions::ExactlyOneSetOptions => format!(
            "does not support {}",
            crate::analyzer::alter::written_alter_action(action)
        ),
    };
    Err(Error::product_restriction(
        Some(action.span()),
        format!("ALTER {} {restriction}", entity.written()),
    ))
}

impl Analyzer<'_> {
    pub(in crate::analyzer) fn resolve_create_entity(
        &mut self,
        stmt: &ast::CreateEntityStatement,
    ) -> Result<r::Statement> {
        let entity = entity_of(&stmt.entity_type);
        if let Some(clause) = &stmt.with_condition {
            return Err(Error::product_restriction(
                Some(clause.span),
                "WITH CONDITION is not supported.",
            ));
        }
        reject_entity_feature(entity, DdlVerb::Create)?;
        reject_entity_verb(entity, DdlVerb::Create, stmt.span)?;
        let statement = format!("CREATE {}", stmt.entity_type.name);
        let create_mode = create_mode(
            stmt.span,
            stmt.is_or_replace,
            stmt.is_if_not_exists,
            &statement,
        )?;
        let create_scope = create_scope(stmt.span, stmt.scope, &statement)?;
        reject_temporary_entity(stmt)?;
        let (entity_body_json, entity_body_text) = match &stmt.body {
            Some(body) => self.resolve_entity_body(body)?,
            None => (None, None),
        };
        Ok(r::Statement::CreateEntity(r::CreateEntityStmt {
            hint_list: Vec::new(),
            name_path: identifier_vector(&stmt.name),
            create_scope,
            create_mode,
            entity_type: stmt.entity_type.name.clone(),
            entity_body_json,
            entity_body_text,
            option_list: self.resolve_options_list(stmt.options.as_ref(), None)?,
        }))
    }

    fn resolve_entity_body(
        &mut self,
        body: &ast::Expr,
    ) -> Result<(Option<String>, Option<String>)> {
        match self.resolve_expr(body, &Scope::empty())? {
            r::Expr::Literal {
                value: r::Value::Json(image),
                ..
            } => Ok((Some(image), None)),
            r::Expr::Literal {
                value: r::Value::String(text),
                ..
            } => Ok((None, Some(text))),
            _ => unreachable!("an entity body is a JSON or string literal"),
        }
    }

    pub(in crate::analyzer) fn resolve_alter_entity(
        &mut self,
        stmt: &ast::AlterEntityStatement,
    ) -> Result<r::Statement> {
        let entity = entity_of(&stmt.entity_type);
        let actions = &stmt.actions.actions;
        if entity.alter_actions() == AlterActions::ExactlyOneSetOptions
            && !matches!(actions.as_slice(), [ast::AlterAction::SetOptions { .. }])
        {
            return Err(Error::product_restriction(
                Some(stmt.span),
                format!(
                    "ALTER {} statements accept and require exactly one action which must be SET \
                     OPTIONS. A single SET OPTIONS action may contain multiple comma-delimited \
                     option assignments.",
                    entity.written()
                ),
            ));
        }
        if stmt.name.is_none() && entity.alter_requires_a_path() {
            return Err(Error::product_restriction(
                Some(stmt.actions.span),
                format!(
                    "ALTER {} statements require a path expression.",
                    entity.written()
                ),
            ));
        }
        for action in actions {
            reject_entity_alter_action(entity, action)?;
        }
        reject_entity_verb(entity, DdlVerb::Alter, stmt.span)?;
        let mut alter_action_list = Vec::with_capacity(actions.len());
        for action in actions {
            alter_action_list.push(self.resolve_entity_alter_action(entity, action)?);
        }
        Ok(r::Statement::AlterEntity(r::AlterEntityStmt {
            hint_list: Vec::new(),
            name_path: stmt.name.as_ref().map_or_default(identifier_vector),
            alter_action_list,
            entity_type: stmt.entity_type.name.clone(),
            is_if_exists: stmt.is_if_exists,
        }))
    }

    fn resolve_entity_alter_action(
        &mut self,
        entity: Entity,
        action: &ast::AlterAction,
    ) -> Result<r::AlterAction> {
        match action {
            ast::AlterAction::SetOptions { options, .. } => Ok(r::AlterAction::SetOptions {
                option_list: self.resolve_options_list(Some(options), None)?,
            }),
            ast::AlterAction::SetAs { .. } => Err(Error::unsupported(format!(
                "the SET AS body of ALTER {} (BigQuery resolves it, and bigquerysql models no \
                 generic entity body on an alter action)",
                entity.written()
            ))),
            rejected => unreachable!(
                "`reject_entity_alter_action` answers {} on ALTER {} before it is resolved",
                crate::analyzer::alter::written_alter_action(rejected),
                entity.written()
            ),
        }
    }

    pub(in crate::analyzer) fn resolve_drop_entity(
        &mut self,
        stmt: &ast::DropEntityStatement,
    ) -> Result<r::Statement> {
        let entity = entity_of(&stmt.entity_type);
        reject_entity_feature(entity, DdlVerb::Drop)?;
        reject_entity_verb(entity, DdlVerb::Drop, stmt.span)?;
        Ok(r::Statement::Drop(r::DropStmt {
            hint_list: Vec::new(),
            object_type: stmt.entity_type.name.clone(),
            is_if_exists: stmt.is_if_exists,
            name_path: identifier_vector(&stmt.name),
            drop_mode: r::DropMode::Unspecified,
        }))
    }
}
