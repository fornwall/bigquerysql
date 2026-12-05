use super::Analyzer;
use super::ddl::{create_modifiers, create_statement_options, identifier_vector};
use super::scope::Scope;
use crate::ast;
use crate::error::{Error, Result, Span};
use crate::product::DdlVerb;
use crate::product::entity::{AlterActions, Entity, VerbRefusal};
use crate::resolved as r;

fn entity_of(written: &ast::Identifier) -> Entity {
    match Entity::of(&written.name) {
        Some(entity) => entity,
        None => unreachable!(
            "`parser::entity` accepts only the names `product::entity::Entity::of` knows"
        ),
    }
}

fn refuse_entity_verb(entity: Entity, verb: DdlVerb, span: Span) -> Result<()> {
    match entity.verb_refusal(verb) {
        Some(VerbRefusal::Positioned) => Err(Error::product_restriction(
            Some(span),
            format!("{} {} is not supported", verb.written(), entity.written()),
        )),
        Some(VerbRefusal::Unpositioned) | None => Ok(()),
    }
}

fn refuse_entity_feature(entity: Entity, verb: DdlVerb) -> Result<()> {
    match entity.feature_refusal(verb) {
        Some(sentence) => Err(Error::product_restriction(None, sentence)),
        None => Ok(()),
    }
}

fn refuse_temporary_entity(stmt: &ast::CreateEntityStatement) -> Result<()> {
    if stmt.scope != ast::CreateScope::Temporary {
        return Ok(());
    }
    Err(Error::feature_not_enabled(
        Some(stmt.span),
        format!("CREATE TEMP {} is not supported", stmt.entity_type.name),
    ))
}

fn refuse_entity_alter_action(entity: Entity, action: &ast::AlterAction) -> Result<()> {
    let wrote_set_options = matches!(action, ast::AlterAction::SetOptions { .. });
    let wrote_a_body = matches!(action, ast::AlterAction::SetAs { .. });
    Err(match entity.alter_actions() {
        AlterActions::OnlySetOptions if wrote_set_options => return Ok(()),
        AlterActions::OnlySetOptions => Error::product_restriction(
            Some(action.span()),
            format!(
                "ALTER {} only supports SET OPTIONS operation",
                entity.written()
            ),
        ),
        AlterActions::OnlySetAs if wrote_a_body => return Ok(()),
        AlterActions::OnlySetAs => Error::product_restriction(
            Some(action.span()),
            format!("ALTER {} only supports SET AS operation", entity.written()),
        ),
        AlterActions::SetOptionsOrSetAs if wrote_set_options || wrote_a_body => return Ok(()),
        AlterActions::OwnGrammar if wrote_set_options => return Ok(()),
        AlterActions::SetOptionsOrSetAs | AlterActions::OwnGrammar => Error::product_restriction(
            Some(action.span()),
            format!(
                "ALTER {} does not support {}",
                entity.written(),
                super::alter::written_alter_action(action)
            ),
        ),
        AlterActions::ExactlyOneSetOptions if wrote_set_options => return Ok(()),
        AlterActions::ExactlyOneSetOptions => unreachable!(
            "an entity whose alter action list must be one SET OPTIONS answered before any \
             action was read"
        ),
    })
}

impl Analyzer<'_> {
    pub(super) fn resolve_create_entity(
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
        refuse_entity_feature(entity, DdlVerb::Create)?;
        refuse_entity_verb(entity, DdlVerb::Create, stmt.span)?;
        let written = format!("CREATE {}", stmt.entity_type.name);
        let (create_scope, create_mode) =
            create_statement_options(create_modifiers!(stmt), &written)?;
        refuse_temporary_entity(stmt)?;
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
            _ => unreachable!(
                "`parser::entity::parse_generic_entity_body` accepts a JSON literal or a string \
                 literal and nothing else"
            ),
        }
    }

    pub(super) fn resolve_alter_entity(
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
            refuse_entity_alter_action(entity, action)?;
        }
        refuse_entity_verb(entity, DdlVerb::Alter, stmt.span)?;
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
                "the SET AS body of ALTER {} (the service resolves it, and bigquerysql models no \
                 generic entity body on an alter action)",
                entity.written()
            ))),
            refused => unreachable!(
                "`refuse_entity_alter_action` answers {} on ALTER {} before it is resolved",
                super::alter::written_alter_action(refused),
                entity.written()
            ),
        }
    }

    pub(super) fn resolve_drop_entity(
        &mut self,
        stmt: &ast::DropEntityStatement,
    ) -> Result<r::Statement> {
        let entity = entity_of(&stmt.entity_type);
        refuse_entity_feature(entity, DdlVerb::Drop)?;
        refuse_entity_verb(entity, DdlVerb::Drop, stmt.span)?;
        Ok(r::Statement::Drop(r::DropStmt {
            hint_list: Vec::new(),
            object_type: stmt.entity_type.name.clone(),
            is_if_exists: stmt.is_if_exists,
            name_path: identifier_vector(&stmt.name),
            drop_mode: r::DropMode::Unspecified,
        }))
    }
}
