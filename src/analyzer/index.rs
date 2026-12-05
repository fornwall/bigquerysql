use super::ddl::{create_mode, identifier_vector};
use super::hint_or_option::an_option_name_the_site_refuses_unpositioned;
use super::scope::Scope;
use super::{Analyzer, ExprContext};
use crate::ast;
use crate::error::{Error, Result, Span};
use crate::product::DdlVerb;
use crate::product::index::{
    CreateClause, IndexKind, KeyModifier, NON_PATH_KEY_EXPRESSION, VECTOR_INDEX_TYPE,
    VECTOR_INDEX_TYPE_IS_REQUIRED, VECTOR_OPTIONS_CANNOT_BE_EMPTY, VerbRefusal,
    create_clause_refusal, repeated_column,
};
use crate::resolved as r;

fn kind_of(index_type: ast::IndexType) -> IndexKind {
    match index_type {
        ast::IndexType::Default => IndexKind::Plain,
        ast::IndexType::Search => IndexKind::Search,
        ast::IndexType::Vector => IndexKind::Vector,
        ast::IndexType::Ai => IndexKind::Ai,
    }
}

fn the_verb_the_kind_lacks(kind: IndexKind, verb: DdlVerb, span: Span) -> Result<()> {
    match kind.verb_refusal(verb) {
        Some(VerbRefusal::Positioned(sentence)) => {
            Err(Error::product_restriction(Some(span), sentence))
        }
        Some(VerbRefusal::Unpositioned(sentence)) => {
            Err(Error::product_restriction(None, sentence))
        }
        None => Ok(()),
    }
}

fn resolved_kind(kind: IndexKind) -> r::IndexType {
    kind.resolves_to().unwrap_or_else(|| {
        unreachable!("`the_verb_the_kind_lacks` answered for every kind that does not resolve")
    })
}

impl Analyzer<'_> {
    pub(super) fn resolve_create_index(
        &mut self,
        stmt: &ast::CreateIndexStatement,
    ) -> Result<r::Statement> {
        let kind = kind_of(stmt.index_type);
        the_verb_the_kind_lacks(kind, DdlVerb::Create, stmt.span)?;
        for (clause, written) in [
            (CreateClause::OrReplace, stmt.is_or_replace),
            (CreateClause::Unique, stmt.is_unique),
            (CreateClause::Storing, stmt.storing.is_some()),
        ] {
            if written && let Some(sentence) = create_clause_refusal(kind, clause) {
                return Err(Error::product_restriction(Some(stmt.span), sentence));
            }
        }
        if stmt.is_or_replace && stmt.is_if_not_exists {
            return Err(Error::invalid_clause(
                Some(stmt.span),
                "CREATE INDEX cannot have both OR REPLACE and IF NOT EXISTS",
            ));
        }
        let create_mode = create_mode(stmt.is_or_replace, stmt.is_if_not_exists);
        an_index_clause_the_fork_does_not_model(kind, stmt)?;

        let read_ahead_of_the_catalog = kind
            .options_precede_the_catalog()
            .then(|| self.resolve_created_index_options(kind, stmt.options.as_ref()))
            .transpose()?;

        let (table_scan, scope) =
            self.scan_table_operand(&stmt.target, stmt.table_alias.as_ref())?;

        let index_name = stmt
            .name
            .names
            .last()
            .map_or_else(String::new, |name| name.name.clone());
        let (index_all_columns, index_item_list) =
            self.resolve_index_items(kind, &stmt.items, &index_name, &scope)?;

        let mut storing_expression_list = Vec::new();
        if let Some(storing) = &stmt.storing {
            for expr in &storing.exprs {
                storing_expression_list.push(
                    self.in_context(ExprContext::clause("INDEX STORING Items"), |analyzer| {
                        analyzer.resolve_expr(expr, &scope)
                    })?,
                );
            }
        }

        let option_list = match read_ahead_of_the_catalog {
            Some(option_list) => option_list,
            None => self.resolve_created_index_options(kind, stmt.options.as_ref())?,
        };

        Ok(r::Statement::CreateIndex(r::CreateIndexStmt {
            hint_list: Vec::new(),
            name_path: identifier_vector(&stmt.name),
            create_mode,
            table_name_path: identifier_vector(&stmt.target),
            table_scan,
            index_type: resolved_kind(kind),
            index_all_columns,
            index_item_list,
            storing_expression_list,
            option_list,
        }))
    }

    fn resolve_created_index_options(
        &mut self,
        kind: IndexKind,
        options: Option<&ast::OptionsList>,
    ) -> Result<Vec<r::ResolvedOption>> {
        let written = options.map_or(&[][..], |list| list.entries.as_slice());
        if kind.options_precede_the_catalog() && written.is_empty() {
            return Err(Error::product_restriction(
                None,
                VECTOR_OPTIONS_CANNOT_BE_EMPTY,
            ));
        }
        an_option_name_the_site_refuses_unpositioned(kind.option_site(), written)?;
        let resolved = self.resolve_options_list(options, kind.option_site())?;
        if kind.options_precede_the_catalog()
            && !resolved
                .iter()
                .any(|option| option.name.eq_ignore_ascii_case(VECTOR_INDEX_TYPE))
        {
            return Err(Error::product_restriction(
                None,
                VECTOR_INDEX_TYPE_IS_REQUIRED,
            ));
        }
        Ok(resolved)
    }

    fn resolve_index_items(
        &mut self,
        kind: IndexKind,
        items: &ast::IndexItemList,
        index_name: &str,
        scope: &Scope,
    ) -> Result<(bool, Vec<r::IndexItem>)> {
        let ordering = match &items.items {
            ast::IndexItems::Ordering(ordering) => ordering,
            ast::IndexItems::AllColumns(column_options) => {
                if !kind.indexes_all_columns() {
                    return Err(Error::unsupported(format!(
                        "ALL COLUMNS in CREATE {} (upstream refuses it as `'ALL COLUMNS' is not a \
                         supported index key expression`; no BigQuery reply to one has been \
                         measured)",
                        kind.written()
                    )));
                }
                if column_options.is_some() {
                    return Err(Error::unsupported(
                        "ALL COLUMNS WITH COLUMN OPTIONS in CREATE SEARCH INDEX (upstream \
                         resolves the per-column options; no BigQuery reply to one has been \
                         measured)",
                    ));
                }
                return Ok((true, Vec::new()));
            }
            ast::IndexItems::AutoColumns => {
                return Err(Error::unsupported(format!(
                    "AUTO COLUMNS in CREATE {} (upstream keeps it for an AI index only, and \
                     CREATE AI INDEX is refused outright)",
                    kind.written()
                )));
            }
        };
        if kind.indexes_exactly_one_column() && ordering.len() != 1 {
            return Err(Error::product_restriction(
                Some(items.span),
                kind.one_column_only(),
            ));
        }
        let mut resolved: Vec<r::IndexItem> = Vec::with_capacity(ordering.len());
        for item in ordering {
            if !matches!(item.expr.unparenthesized(), ast::Expr::Path(_)) {
                return Err(Error::product_restriction(
                    Some(item.span),
                    NON_PATH_KEY_EXPRESSION,
                ));
            }
            refuse_an_index_item_modifier(kind, item)?;
            let column_ref = self.resolve_expr(&item.expr, scope)?;
            let r::Expr::ColumnRef { column, .. } = &column_ref else {
                return Err(Error::unsupported(format!(
                    "a CREATE {} key expression that is not a column of the indexed table \
                     (upstream resolves it into `computed_columns_list`; no BigQuery reply to \
                     one has been measured)",
                    kind.written()
                )));
            };
            if resolved.iter().any(|earlier| match &earlier.column_ref {
                r::Expr::ColumnRef { column: seen, .. } => seen.id == column.id,
                _ => false,
            }) {
                return Err(Error::duplicate_name(
                    Some(item.span),
                    repeated_column(index_name, &column.name),
                ));
            }
            resolved.push(r::IndexItem { column_ref });
        }
        Ok((false, resolved))
    }

    pub(super) fn resolve_alter_index(
        &mut self,
        stmt: &ast::AlterIndexStatement,
    ) -> Result<r::Statement> {
        let kind = kind_of(stmt.index_type);
        the_verb_the_kind_lacks(kind, DdlVerb::Alter, stmt.span)?;
        let Some(table_name) = &stmt.table_name else {
            return Err(Error::product_restriction(
                None,
                kind.missing_on_clause(DdlVerb::Alter),
            ));
        };
        let actions = &stmt.actions.actions;
        for action in actions {
            refuse_an_alter_index_action_gate(kind, action)?;
        }

        let mut read_ahead_of_the_catalog: Vec<Option<Vec<r::ResolvedOption>>> =
            vec![None; actions.len()];
        if kind.options_precede_the_catalog() {
            for (at, action) in actions.iter().enumerate() {
                if let ast::AlterAction::SetOptions { options, .. } = action {
                    an_option_name_the_site_refuses_unpositioned(
                        kind.option_site(),
                        &options.entries,
                    )?;
                    read_ahead_of_the_catalog[at] =
                        Some(self.resolve_options_list(Some(options), kind.option_site())?);
                }
            }
        }

        let (table_scan, _) = self.scan_table(table_name, None)?;

        let mut alter_action_list = Vec::with_capacity(actions.len());
        for (at, action) in actions.iter().enumerate() {
            alter_action_list.push(match action {
                ast::AlterAction::Rebuild { .. } => r::AlterAction::Rebuild,
                ast::AlterAction::SetOptions { options, .. } => r::AlterAction::SetOptions {
                    option_list: match read_ahead_of_the_catalog[at].take() {
                        Some(option_list) => option_list,
                        None => self.resolve_options_list(Some(options), None)?,
                    },
                },
                other => {
                    return Err(Error::unsupported(format!(
                        "{} on ALTER {} (the service reaches the indexed table first and then \
                         refuses every ALTER on this account for want of a BACKGROUND \
                         reservation, so no reply to this action has been measured)",
                        super::alter::written_alter_action(other),
                        kind.written()
                    )));
                }
            });
        }
        Ok(r::Statement::AlterIndex(r::AlterIndexStmt {
            hint_list: Vec::new(),
            name_path: identifier_vector(&stmt.name),
            table_name_path: identifier_vector(table_name),
            index_type: resolved_kind(kind),
            table_scan: Some(table_scan),
            alter_action_list,
            is_if_exists: stmt.is_if_exists,
        }))
    }

    pub(super) fn resolve_drop_index(
        &mut self,
        stmt: &ast::DropObjectStatement,
        index_type: ast::IndexType,
    ) -> Result<r::Statement> {
        let kind = kind_of(index_type);
        the_verb_the_kind_lacks(kind, DdlVerb::Drop, stmt.span)?;
        let Some(target) = &stmt.target else {
            return Err(Error::product_restriction(
                None,
                kind.missing_on_clause(DdlVerb::Drop),
            ));
        };
        let [name] = &stmt.name.names[..] else {
            return Err(Error::invalid_clause(
                Some(stmt.name.span),
                kind.dropped_index_is_not_a_path(),
            ));
        };
        Ok(r::Statement::DropIndex(r::DropIndexStmt {
            hint_list: Vec::new(),
            is_if_exists: stmt.is_if_exists,
            name: name.name.clone(),
            table_name_path: identifier_vector(target),
            index_type: resolved_kind(kind),
        }))
    }
}

fn an_index_clause_the_fork_does_not_model(
    kind: IndexKind,
    stmt: &ast::CreateIndexStatement,
) -> Result<()> {
    if stmt.unnest.is_some() {
        return Err(Error::unsupported(format!(
            "the UNNEST clause of CREATE {} (upstream resolves it into \
             `unnest_expressions_list`; no BigQuery reply to one has been measured)",
            kind.written()
        )));
    }
    if stmt.with_connection.is_some() {
        return Err(Error::unsupported(format!(
            "the WITH CONNECTION clause of CREATE {} (upstream keeps it for an AI index \
             only, and no BigQuery reply to one on a search or vector index has been \
             measured)",
            kind.written()
        )));
    }
    if let Some(partition_by) = &stmt.partition_by {
        return Err(match kind {
            IndexKind::Search => Error::product_restriction(
                Some(partition_by.span),
                format!(
                    "PARTITION BY is not supported for CREATE {}.",
                    kind.written()
                ),
            ),
            IndexKind::Vector => Error::unsupported(
                "the PARTITION BY clause of CREATE VECTOR INDEX (the service answers \
                 `Partition by clause is not supported for IVF index type.`, a sentence that \
                 names the index type, and only IVF has been measured)",
            ),
            IndexKind::Plain | IndexKind::Ai => unreachable!(
                "`the_verb_the_kind_lacks` answered for every kind that does not resolve"
            ),
        });
    }
    Ok(())
}

fn refuse_an_index_item_modifier(kind: IndexKind, item: &ast::OrderingExpression) -> Result<()> {
    for (modifier, written) in [
        (
            KeyModifier::Direction,
            item.direction != ast::OrderingDirection::Unspecified,
        ),
        (KeyModifier::NullOrder, item.null_order.is_some()),
    ] {
        if written {
            return Err(Error::product_restriction(
                Some(item.expr.span()),
                kind.key_expression_modifier(modifier),
            ));
        }
    }
    for (clause, present) in [
        ("COLLATE", item.collate.is_some()),
        ("OPTIONS", item.options.is_some()),
    ] {
        if present {
            return Err(Error::unsupported(format!(
                "{clause} on a CREATE {} key expression (the service reads a key \
                 expression's own OPTIONS list with an option map of its own, and the set \
                 that map admits is unmeasured)",
                kind.written()
            )));
        }
    }
    Ok(())
}

fn refuse_an_alter_index_action_gate(kind: IndexKind, action: &ast::AlterAction) -> Result<()> {
    let gated = matches!(
        action,
        ast::AlterAction::RenameTo { .. }
            | ast::AlterAction::SetCollate { .. }
            | ast::AlterAction::SetAs { .. }
    );
    if !gated {
        return Ok(());
    }
    Err(Error::product_restriction(
        Some(action.span()),
        kind.alter_action_refusal(&super::alter::written_alter_action(action)),
    ))
}
