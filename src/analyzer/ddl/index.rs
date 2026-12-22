use super::{create_mode, identifier_vector};
use crate::analyzer::Analyzer;
use crate::analyzer::hint_or_option::{option_entries, reject_unpositioned_option_names};
use crate::analyzer::scope::Scope;
use crate::ascii::EqIgnoreCase as _;
use crate::ast;
use crate::bigquery::DdlVerb;
use crate::bigquery::option_setting::failed_to_set;
use crate::catalog::TableKind;
use crate::error::{Error, Result, Span};
use crate::resolved as r;

/// The types of vector index, each with the option that only it has.
const VECTOR_INDEX_TYPES: [(&str, &str); 2] =
    [("IVF", "ivf_options"), ("TREE_AH", "tree_ah_options")];
const DISTANCE_TYPES: [&str; 3] = ["COSINE", "DOT_PRODUCT", "EUCLIDEAN"];

fn written_string(option: &r::ResolvedOption) -> Option<&str> {
    match &option.value {
        r::Expr::Literal {
            value: r::Value::String(written),
            ..
        } => Some(written),
        _ => None,
    }
}

fn check_vector_index_value(option: &r::ResolvedOption, name_span: Span) -> Result<()> {
    let Some(written) = written_string(option) else {
        return Ok(());
    };
    let name = option.name.to_ascii_lowercase();
    let is_valid = match name.as_str() {
        "index_type" => (VECTOR_INDEX_TYPES.iter()).any(|(ty, _)| ty.eq_ignore_case(written)),
        "distance_type" => DISTANCE_TYPES.iter().any(|ty| ty.eq_ignore_case(written)),
        _ => true,
    };
    if is_valid {
        return Ok(());
    }
    let message = format!("'{written}' is not a valid value; {}", failed_to_set(&name));
    Err(Error::bigquery_restriction(Some(name_span), message))
}

/// The error of an option that the type of the vector index does not have.
fn option_of_another_vector_index(options: &[r::ResolvedOption]) -> Option<String> {
    let set = |name: &str| (options.iter()).find(|option| option.name.eq_ignore_case(name));
    let index_type = written_string(set("index_type")?)?;
    let (_, option) = VECTOR_INDEX_TYPES.iter().find(|(ty, option)| {
        !ty.eq_ignore_case(index_type)
            && set(option).is_some_and(|option| !option.value.is_null_literal())
    })?;
    Some(format!(
        "'{option}' cannot be specified when '{}' index type is chosen",
        index_type.to_ascii_uppercase()
    ))
}

impl Analyzer<'_> {
    pub(in crate::analyzer) fn resolve_create_index(
        &mut self,
        stmt: &ast::CreateIndexStatement,
    ) -> Result<r::Statement> {
        let kind = stmt
            .index_type
            .check_statement(DdlVerb::Create, stmt.span)?;
        if let Some(message) = kind.unsupported_create_clause(stmt) {
            return Err(Error::bigquery_restriction(Some(stmt.span), message));
        }
        let create_mode = create_mode(
            stmt.span,
            stmt.is_or_replace,
            stmt.is_if_not_exists,
            "CREATE INDEX",
        )?;
        reject_unsupported_index_clause(kind, stmt)?;

        let options_come_first = kind == r::IndexType::Vector;
        let mut option_list = if options_come_first {
            self.resolve_created_index_options(kind, stmt.options.as_ref())?
        } else {
            Vec::new()
        };

        let (table_scan, scope) =
            self.scan_table_operand(&stmt.target, stmt.table_alias.as_ref())?;
        let unindexed = match table_scan.table.kind() {
            Some(TableKind::Snapshot) => Some("SNAPSHOT"),
            Some(TableKind::View) => Some("VIEW"),
            _ => None,
        };
        if let Some(table) = unindexed {
            let index = kind.label().to_ascii_lowercase();
            return Err(Error::invalid_value(
                None,
                format!("Cannot create {index} index on table of type {table}"),
            ));
        }
        if options_come_first && let Some(message) = option_of_another_vector_index(&option_list) {
            return Err(Error::bigquery_restriction(None, message));
        }

        let index_name = stmt
            .name
            .names
            .last()
            .map_or_default(|name| name.name.clone());
        let (index_all_columns, index_item_list) =
            self.resolve_index_items(kind, &stmt.items, &index_name, &scope)?;

        let mut storing_expression_list = Vec::new();
        if let Some(storing) = &stmt.storing {
            for expr in storing {
                storing_expression_list.push(self.resolve_expr_in(
                    "INDEX STORING Items",
                    expr,
                    &scope,
                )?);
            }
        }

        if !options_come_first {
            option_list = self.resolve_created_index_options(kind, stmt.options.as_ref())?;
        }

        Ok(r::Statement::CreateIndex(r::CreateIndexStmt {
            hint_list: Vec::new(),
            name_path: identifier_vector(&stmt.name),
            create_mode,
            table_name_path: identifier_vector(&stmt.target),
            table_scan,
            index_type: kind,
            index_all_columns,
            index_item_list,
            storing_expression_list,
            option_list,
        }))
    }

    fn resolve_created_index_options(
        &mut self,
        kind: r::IndexType,
        options: Option<&ast::OptionsList>,
    ) -> Result<Vec<r::ResolvedOption>> {
        let entries = option_entries(options);
        if kind == r::IndexType::Vector && entries.is_empty() {
            return Err(Error::bigquery_restriction(
                None,
                "Vector Index options cannot be empty.",
            ));
        }
        reject_unpositioned_option_names(kind.option_target(), entries)?;
        let resolved = self.resolve_options_list(options, Some(kind.option_target()))?;
        if kind == r::IndexType::Vector {
            for (entry, option) in entries.iter().zip(&resolved) {
                check_vector_index_value(option, entry.name.span)?;
            }
            if !resolved.iter().any(|option| {
                option.name.eq_ignore_case("index_type") && !option.value.is_null_literal()
            }) {
                return Err(Error::bigquery_restriction(None, "Index type is required."));
            }
        }
        Ok(resolved)
    }

    fn resolve_index_items(
        &mut self,
        kind: r::IndexType,
        items: &ast::IndexItemList,
        index_name: &str,
        scope: &Scope,
    ) -> Result<(bool, Vec<r::IndexItem>)> {
        if kind == r::IndexType::Vector && items.len() != 1 {
            return Err(Error::bigquery_restriction(
                Some(items.span),
                " One and only one column is required to be indexed when creating vector index",
            ));
        }
        let mut resolved: Vec<r::IndexItem> = Vec::with_capacity(items.len());
        for item in items {
            let item = match item {
                ast::IndexItem::Ordering(item) => item,
                ast::IndexItem::AllColumns { columns, .. } => {
                    if kind != r::IndexType::Search {
                        return Err(Error::unsupported(format!(
                            "ALL COLUMNS in CREATE {} (GoogleSQL rejects it as `'ALL COLUMNS' is not a \
                             supported index key expression`; BigQuery's response is not known)",
                            kind.sql()
                        )));
                    }
                    if columns.column_options.is_some() {
                        return Err(Error::unsupported(
                            "ALL COLUMNS WITH COLUMN OPTIONS in CREATE SEARCH INDEX (GoogleSQL \
                             resolves the per-column options; BigQuery's response is not known)",
                        ));
                    }
                    return Ok((true, Vec::new()));
                }
                ast::IndexItem::AutoColumns { .. } => {
                    return Err(Error::unsupported(format!(
                        "AUTO COLUMNS in CREATE {} (GoogleSQL accepts it on an AI index only, and \
                         CREATE AI INDEX is not supported)",
                        kind.sql()
                    )));
                }
            };
            if !matches!(item.expr.unparenthesized(), ast::Expr::Path(_)) {
                return Err(Error::bigquery_restriction(
                    Some(item.span),
                    "Non-path index key expression for CREATE INDEX is not supported yet",
                ));
            }
            reject_index_item_modifier(kind, item)?;
            let column_ref = self.resolve_expr(&item.expr, scope)?;
            let r::Expr::ColumnRef { column, .. } = &column_ref else {
                return Err(Error::unsupported(format!(
                    "a CREATE {} key that names something other than a column of the indexed \
                     table, such as a field of one (GoogleSQL indexes it as a computed column; \
                     BigQuery's response is not known)",
                    kind.sql()
                )));
            };
            if resolved.iter().any(|earlier| match &earlier.column_ref {
                r::Expr::ColumnRef { column: seen, .. } => seen.id == column.id,
                _ => false,
            }) {
                return Err(Error::duplicate_name(
                    Some(item.span),
                    format!(
                        "Column {} found multiple times in {index_name}",
                        column.name
                    ),
                ));
            }
            resolved.push(r::IndexItem { column_ref });
        }
        Ok((false, resolved))
    }

    pub(in crate::analyzer) fn resolve_alter_index(
        &mut self,
        stmt: &ast::AlterIndexStatement,
    ) -> Result<r::Statement> {
        let kind = stmt.index_type.check_statement(DdlVerb::Alter, stmt.span)?;
        let Some(table_name) = &stmt.table_name else {
            return Err(kind.missing_on_clause(DdlVerb::Alter));
        };
        let actions = &stmt.actions;
        for action in actions {
            reject_unsupported_alter_index_action(kind, action)?;
        }

        let mut option_lists = Vec::new();
        if kind == r::IndexType::Vector {
            for action in actions {
                if let ast::AlterAction::SetOptions { options, .. } = action {
                    reject_unpositioned_option_names(kind.option_target(), options)?;
                    option_lists.push(
                        self.resolve_options_list(Some(options), Some(kind.option_target()))?,
                    );
                }
            }
        }
        let mut option_lists = option_lists.into_iter();

        let (table_scan, _) = self.scan_table(table_name, None)?;

        let mut alter_action_list = Vec::with_capacity(actions.len());
        for action in actions {
            alter_action_list.push(match action {
                ast::AlterAction::Rebuild { .. } => r::AlterAction::Rebuild,
                ast::AlterAction::SetOptions { options, .. } => r::AlterAction::SetOptions {
                    option_list: match option_lists.next() {
                        Some(option_list) => option_list,
                        None => self.resolve_options_list(Some(options), None)?,
                    },
                },
                other => {
                    return Err(Error::unsupported(format!(
                        "{} on ALTER {} (BigQuery requires a BACKGROUND reservation for such an \
                         ALTER, so its response to this action is not known)",
                        crate::analyzer::alter::action_name(other),
                        kind.sql()
                    )));
                }
            });
        }
        Ok(r::Statement::AlterIndex(r::AlterIndexStmt {
            hint_list: Vec::new(),
            name_path: identifier_vector(&stmt.name),
            table_name_path: identifier_vector(table_name),
            index_type: kind,
            table_scan: Some(table_scan),
            alter_action_list,
            is_if_exists: stmt.is_if_exists,
        }))
    }

    pub(in crate::analyzer) fn resolve_drop_index(
        &mut self,
        stmt: &ast::DropObjectStatement,
        index_type: ast::IndexType,
    ) -> Result<r::Statement> {
        let kind = index_type.check_statement(DdlVerb::Drop, stmt.span)?;
        let Some(target) = &stmt.target else {
            return Err(kind.missing_on_clause(DdlVerb::Drop));
        };
        let [name] = &stmt.name.names[..] else {
            return Err(Error::invalid_clause(
                Some(stmt.name.span),
                format!(
                    "The DROP {} statement requires an index name, not a path",
                    kind.sql()
                ),
            ));
        };
        Ok(r::Statement::DropIndex(r::DropIndexStmt {
            hint_list: Vec::new(),
            is_if_exists: stmt.is_if_exists,
            name: name.name.clone(),
            table_name_path: identifier_vector(target),
            index_type: kind,
        }))
    }
}

fn reject_unsupported_index_clause(
    kind: r::IndexType,
    stmt: &ast::CreateIndexStatement,
) -> Result<()> {
    if stmt.unnest.is_some() {
        return Err(Error::unsupported(format!(
            "the UNNEST clause of CREATE {} (BigQuery's response to it is not known)",
            kind.sql()
        )));
    }
    if stmt.with_connection.is_some() {
        return Err(Error::unsupported(format!(
            "the WITH CONNECTION clause of CREATE {} (GoogleSQL accepts it on an AI index \
             only, and BigQuery's response to it on a search or vector index is not known)",
            kind.sql()
        )));
    }
    if let Some(partition_by) = &stmt.partition_by {
        return Err(match kind {
            r::IndexType::Search => Error::bigquery_restriction(
                Some(partition_by.span),
                format!("PARTITION BY is not supported for CREATE {}.", kind.sql()),
            ),
            r::IndexType::Vector => Error::unsupported(
                "the PARTITION BY clause of CREATE VECTOR INDEX (BigQuery rejects it as \
                 `Partition by clause is not supported for IVF index type.`, a sentence that \
                 names the index type, and only IVF has been tested)",
            ),
        });
    }
    Ok(())
}

fn reject_index_item_modifier(kind: r::IndexType, item: &ast::OrderingExpression) -> Result<()> {
    for (modifier, is_present) in [
        (
            "ASC or DESC",
            item.direction != ast::OrderingDirection::Unspecified,
        ),
        ("NULL order", item.null_order.is_some()),
    ] {
        if is_present {
            return Err(Error::bigquery_restriction(
                Some(item.expr.span()),
                format!(
                    "Key expression with {modifier} option for CREATE {} is not allowed",
                    kind.sql()
                ),
            ));
        }
    }
    for (clause, present) in [
        ("COLLATE", item.collate.is_some()),
        ("OPTIONS", item.options.is_some()),
    ] {
        if present {
            return Err(Error::unsupported(format!(
                "{clause} on a CREATE {} key expression (BigQuery checks a key \
                 expression's own OPTIONS list against a separate set of option names, which \
                 is not known)",
                kind.sql()
            )));
        }
    }
    Ok(())
}

fn reject_unsupported_alter_index_action(
    kind: r::IndexType,
    action: &ast::AlterAction,
) -> Result<()> {
    match action {
        ast::AlterAction::RenameTo { .. }
        | ast::AlterAction::SetCollate { .. }
        | ast::AlterAction::SetAs { .. } => Err(Error::bigquery_restriction(
            Some(action.span()),
            kind.unsupported_alter_action(&crate::analyzer::alter::action_name(action)),
        )),
        _ => Ok(()),
    }
}
