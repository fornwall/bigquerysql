use super::{create_mode_of, identifier_vector};
use crate::analyzer::alter::{action_name, unsupported_action_error};
use crate::analyzer::hint_or_option::{option_entries, reject_unpositioned_option_names};
use crate::analyzer::scope::Scope;
use crate::analyzer::{Analyzer, ColumnIdSet};
use crate::ascii::EqIgnoreCase as _;
use crate::ast;
use crate::bigquery::DdlVerb;
use crate::catalog::TableKind;
use crate::error::{AnalysisKind, Error, Result, Span};
use crate::resolved as r;

/// The types of vector index, each with the option that only it has.
const VECTOR_INDEX_TYPES: [(&str, &str); 2] =
    [("IVF", "ivf_options"), ("TREE_AH", "tree_ah_options")];

fn written_string(option: &r::ResolvedOption) -> Option<&str> {
    match option.value.as_literal()? {
        r::Value::String(written) => Some(written),
        _ => None,
    }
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
    pub(crate) fn resolve_create_index(
        &mut self,
        stmt: &ast::CreateIndexStatement,
    ) -> Result<r::Statement> {
        let kind = stmt
            .index_type
            .check_statement(DdlVerb::Create, stmt.span)?;
        if let Some(error) = kind.unsupported_create_clause(stmt) {
            return Err(error);
        }
        let create_mode = create_mode_of!(stmt, "CREATE INDEX")?;

        let options_come_first = kind == r::IndexType::Vector;
        let mut option_list = if options_come_first {
            self.resolve_created_index_options(kind, stmt.options.as_ref())?
        } else {
            Vec::new()
        };

        let (table_scan, scope) =
            self.scan_table_operand(&stmt.target, stmt.table_alias.as_ref())?;
        let connection = if kind == r::IndexType::Ai {
            self.resolve_with_connection_clause(stmt.with_connection.as_ref())?
        } else {
            None
        };
        let unindexed = match table_scan.table.kind {
            TableKind::Snapshot => Some("SNAPSHOT"),
            TableKind::View => Some("VIEW"),
            _ => None,
        };
        if let Some(table) = unindexed {
            let index = kind.label().to_ascii_lowercase();
            return Err(Error::analysis(
                AnalysisKind::InvalidValue,
                format!("Cannot create {index} index on table of type {table}"),
            ));
        }
        if options_come_first && let Some(message) = option_of_another_vector_index(&option_list) {
            reject!("{message}");
        }

        let mut columns = IndexColumns {
            index_name: stmt.name.names.last().map_or("", |name| &name.name),
            seen: ColumnIdSet::default(),
        };
        let index_auto_columns = kind == r::IndexType::Ai
            && matches!(stmt.items[..], [ast::IndexItem::AutoColumns { .. }]);
        let (index_all_columns, index_item_list) = if index_auto_columns {
            (false, Vec::new())
        } else {
            self.resolve_index_items(kind, &stmt.items, &mut columns, &scope)?
        };
        let mut storing_expression_list = Vec::new();
        for expr in stmt.storing.iter().flatten() {
            let stored = self.resolve_expr_in("INDEX STORING Items", expr, &scope)?;
            columns.reject_repeated(&stored, expr.span())?;
            storing_expression_list.push(stored);
        }
        let partition_by_list = match &stmt.partition_by {
            None => Vec::new(),
            Some(clause) if kind != r::IndexType::Vector => {
                let message = format!("PARTITION BY is not supported for CREATE {}.", kind.sql());
                reject!(clause.span, "{message}");
            }
            Some(clause) => self.resolve_partitioning(&clause.exprs, "PARTITION BY", &scope)?,
        };
        if kind != r::IndexType::Ai
            && let Some(clause) = &stmt.with_connection
        {
            return Err(unsupported_in_create(
                "WITH CONNECTION is not supported",
                kind,
                clause.span,
            ));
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
            index_auto_columns,
            index_item_list,
            storing_expression_list,
            partition_by_list,
            connection,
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
            reject!("Vector Index options cannot be empty.");
        }
        reject_unpositioned_option_names(kind.option_target(), entries)?;
        let resolved = self.resolve_options_list(options, Some(kind.option_target()))?;
        if kind == r::IndexType::Vector
            && !resolved.iter().any(|option| {
                option.name.eq_ignore_case("index_type") && !option.value.is_null_literal()
            })
        {
            reject!("Index type is required.");
        }
        Ok(resolved)
    }

    fn resolve_index_items(
        &mut self,
        kind: r::IndexType,
        items: &ast::IndexItemList,
        columns: &mut IndexColumns<'_>,
        scope: &Scope,
    ) -> Result<(bool, Vec<r::IndexItem>)> {
        let is_search = kind == r::IndexType::Search;
        if kind == r::IndexType::Vector && items.len() != 1 {
            reject!(
                items.span,
                " One and only one column is required to be indexed when creating vector index"
            );
        }
        let unsupported = |key: &str| {
            let problem = format!("'{key}' is not a supported index key expression");
            Err(unsupported_in_create(&problem, kind, items.span))
        };
        let (all_columns, items) = match &items[..] {
            [ast::IndexItem::AllColumns { columns, .. }] if is_search => {
                (true, columns.column_options.as_deref())
            }
            [ast::IndexItem::AllColumns { .. }] => return unsupported("ALL COLUMNS"),
            [ast::IndexItem::AutoColumns { .. }] => return unsupported("AUTO COLUMNS"),
            _ => (false, Some(items)),
        };
        let mut resolved = Vec::new();
        for item in items.into_iter().flatten() {
            let ast::IndexItem::Ordering(item) = item else {
                continue;
            };
            let reject = |message: &str| {
                let message = message.to_owned();
                Err(invalid!(item.span, "{message}"))
            };
            if all_columns && option_entries(item.options.as_ref()).is_empty() {
                return reject(
                    "There must be at least one option specified in WITH COLUMN OPTIONS clause.",
                );
            }
            if !matches!(item.expr.unparenthesized(), ast::Expr::Path(_)) {
                return reject(if all_columns {
                    "Non-path index key expression for CREATE INDEX is notsupported yet"
                } else {
                    "Non-path index key expression for CREATE INDEX is not supported yet"
                });
            }
            reject_repeated_option_names(option_entries(item.options.as_ref()))?;
            let target = Some(kind.item_option_target());
            let option_list = self.resolve_options_list(item.options.as_ref(), target)?;
            let column_ref = self.resolve_expr(&item.expr, scope)?;
            columns.reject_repeated(&column_ref, item.span)?;
            let modifier = if item.direction != ast::OrderingDirection::Unspecified {
                Some("ASC or DESC")
            } else {
                item.null_order.is_some().then_some("NULL order")
            };
            if let Some(modifier) = modifier {
                return reject(&format!(
                    "Key expression with {modifier} option for CREATE {} is not allowed",
                    kind.sql()
                ));
            }
            if !matches!(column_ref, r::Expr::ColumnRef { .. }) {
                let what = if matches!(column_ref, r::Expr::MakeStruct { .. }) {
                    "expressions to define index keys"
                } else {
                    "nested fields"
                };
                return reject(&format!(
                    "CREATE {} does not yet support {what}, only column name is supported",
                    kind.sql()
                ));
            }
            resolved.push(r::IndexItem {
                column_ref,
                option_list,
            });
        }
        Ok((all_columns, resolved))
    }

    pub(crate) fn resolve_alter_index(
        &mut self,
        stmt: &ast::AlterIndexStatement,
    ) -> Result<r::Statement> {
        let kind = stmt.index_type.check_statement(DdlVerb::Alter, stmt.span)?;
        let Some(table_name) = &stmt.table_name else {
            return Err(kind.missing_on_clause(DdlVerb::Alter));
        };
        let actions = &stmt.actions;
        let mut refusals = actions.iter();
        if let Some(error) = refusals.find_map(|action| unsupported_action(kind, action)) {
            return Err(error);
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
                        action_name(other),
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

    pub(crate) fn resolve_drop_index(
        &mut self,
        stmt: &ast::DropObjectStatement,
        index_type: ast::IndexType,
    ) -> Result<r::Statement> {
        let kind = index_type.check_statement(DdlVerb::Drop, stmt.span)?;
        let Some(target) = &stmt.target else {
            return Err(kind.missing_on_clause(DdlVerb::Drop));
        };
        let [name] = &stmt.name.names[..] else {
            reject!(
                stmt.name.span,
                "The DROP {} statement requires an index name, not a path",
                kind.sql()
            );
        };
        Ok(r::Statement::DropIndex(r::DropIndexStmt {
            hint_list: Vec::new(),
            is_if_exists: stmt.is_if_exists,
            name: name.name.to_string(),
            table_name_path: identifier_vector(target),
            index_type: kind,
        }))
    }
}

/// BigQuery compares the names of the options of an indexed column as they are written.
fn reject_repeated_option_names(options: &[ast::OptionsEntry]) -> Result<()> {
    for (index, option) in options.iter().enumerate() {
        let name = option.name.as_str();
        if (options[..index].iter()).any(|before| before.name.as_str() == name) {
            reject!(option.name.span, "Duplicate option name {name}");
        }
    }
    Ok(())
}

/// The columns that a created index names.
struct IndexColumns<'a> {
    index_name: &'a str,
    seen: ColumnIdSet,
}

impl IndexColumns<'_> {
    fn reject_repeated(&mut self, expr: &r::Expr, span: Span) -> Result<()> {
        match expr {
            r::Expr::ColumnRef { column, .. } if !self.seen.insert(column.id) => {
                let (name, index) = (&column.name, self.index_name);
                let message = format!("Column {name} found multiple times in {index}");
                Err(invalid!(span, "{message}"))
            }
            _ => Ok(()),
        }
    }
}

fn unsupported_in_create(problem: &str, kind: r::IndexType, span: Span) -> Error {
    let message = format!("{problem} for CREATE {} statement", kind.sql());
    invalid!(span, "{message}")
}

/// The error for an action that BigQuery does not support for an index of type `kind`.
fn unsupported_action(kind: r::IndexType, action: &ast::AlterAction) -> Option<Error> {
    let is_vector = kind == r::IndexType::Vector;
    let is_supported = match action {
        ast::AlterAction::RenameTo { .. }
        | ast::AlterAction::RenameColumn { .. }
        | ast::AlterAction::SetCollate { .. } => false,
        ast::AlterAction::AddColumn(_) | ast::AlterAction::DropColumn { .. } => !is_vector,
        ast::AlterAction::AlterColumn(column) => {
            !is_vector && matches!(column.kind, ast::AlterColumnKind::SetOptions(_))
        }
        ast::AlterAction::AddStoredColumn { .. } | ast::AlterAction::DropStoredColumn { .. } => {
            is_vector
        }
        _ => true,
    };
    unsupported_action_error(action, kind.sql(), is_supported)
}
