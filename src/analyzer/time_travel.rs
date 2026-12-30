use super::{Analyzer, Scope, catalog_hit, types, value};
use crate::ast;
use crate::ast::visit::Visitable;
use crate::bigquery::tables_before_analysis::unsupported_version;
use crate::bigquery::time_travel;
use crate::catalog::{CatalogError, Table, TableSnapshot};
use crate::error::{Error, Result, Span};
use crate::resolved as r;
use crate::types::Type;
use std::sync::Arc;

/// A `FOR SYSTEM_TIME AS OF` expression that the catalog has accepted for its table.
pub(super) struct AcceptedSnapshot {
    pub(super) expression: r::Expr,
    /// The definition that the table had then, if the catalog finds it.
    pub(super) table: Option<Arc<dyn Table>>,
}

impl Analyzer<'_> {
    pub(super) fn preflight_query_snapshot_parameters(
        &mut self,
        root: ast::visit::Node<'_>,
    ) -> Result<()> {
        let tables = root.catalog_table_paths();
        for (_, clause) in ast::catalog_paths::snapshots_in_source_order(&tables) {
            if clause.expr.descendants().any(|node| {
                matches!(
                    node.as_expr(),
                    Some(ast::Expr::NamedParameter { .. } | ast::Expr::PositionalParameter { .. })
                )
            }) {
                self.resolve_snapshot_expression(clause)?;
            }
        }
        Ok(())
    }

    /// Resolves the time of a table as BigQuery does, by itself and before the statement.
    fn resolve_snapshot_expression(&mut self, clause: &ast::ForVersionClause) -> Result<r::Expr> {
        if let Some(error) = unsupported_version(clause) {
            return Err(error);
        }
        let function_arguments = std::mem::take(&mut self.function_arguments);
        let with_clauses = std::mem::take(&mut self.with_clauses);
        let expression = self.enclosed(
            |enclosing| enclosing.evaluated_before_analysis = true,
            |analyzer| {
                analyzer.in_request_time_zone(|analyzer| {
                    let scope = Scope::default();
                    analyzer.resolve_expr_in("standalone expression", &clause.expr, &scope)
                })
            },
        );
        self.with_clauses = with_clauses;
        self.function_arguments = function_arguments;
        expression
    }

    pub(super) fn resolve_query_for_system_time(
        &mut self,
        path: &ast::PathExpression,
        clause: &ast::ForVersionClause,
    ) -> Result<Box<AcceptedSnapshot>> {
        let snapshot = self.find_snapshot_before_type(path, clause)?;
        check_snapshot_type(&snapshot.expression, clause.expr.span())?;
        Ok(Box::new(snapshot))
    }

    /// Finds the table at `source` as it was at the time of `clause`, whose type the caller checks
    /// next.
    pub(super) fn find_snapshot_before_type(
        &mut self,
        source: &ast::PathExpression,
        clause: &ast::ForVersionClause,
    ) -> Result<AcceptedSnapshot> {
        let (expression, as_timestamp) = self.read_snapshot_time(source, clause)?;
        let table_path = &self.table_lookup_path(source)?;
        let found = self.catalog.find_table_at(&TableSnapshot {
            table_path,
            expression: &expression,
            as_timestamp: Some(&as_timestamp),
        });
        let table = catalog_hit(found, None)
            .map_err(|error| error.with_object_path(table_path.iter().copied()))?;
        Ok(AcceptedSnapshot { expression, table })
    }

    /// Has the catalog evaluate the time of `clause`, and returns its expression and that as a
    /// TIMESTAMP.
    pub(super) fn read_snapshot_time(
        &mut self,
        source: &ast::PathExpression,
        clause: &ast::ForVersionClause,
    ) -> Result<(r::Expr, r::Expr)> {
        let expression = self.resolve_snapshot_expression(clause)?;
        let table_name = source.to_string();
        time_travel::check_snapshot_expression(&expression, |reason| {
            time_travel::table_snapshot_failed_to_evaluate(reason, &table_name)
        })?;
        let as_timestamp = snapshot_cast_to_timestamp(&expression);
        let checked = self.catalog.read_table_snapshot(&TableSnapshot {
            table_path: &self.table_lookup_path(source)?,
            expression: &expression,
            as_timestamp: as_timestamp.as_ref(),
        });
        if let Err(CatalogError::Failed(failure)) = checked {
            return Err(Error::from_catalog_failure(None, failure));
        }
        if expression.is_null_literal() {
            reject!("{}", time_travel::table_snapshot_is_null(&table_name));
        }
        let Some(as_timestamp) = as_timestamp else {
            let from = expression.ty().short_type_name();
            let failure = format!("Unsupported cast from {from} to TIMESTAMP");
            let error = time_travel::table_snapshot_invalid_timestamp(&failure, &table_name);
            reject!("{error}");
        };
        Ok((expression, as_timestamp))
    }

    /// The time of `snapshot`, whose type [`check_snapshot_type`] accepts, as a TIMESTAMP.
    pub(super) fn snapshot_time(&mut self, snapshot: AcceptedSnapshot) -> r::Expr {
        self.in_request_time_zone(|analyzer| analyzer.snapshot_as_timestamp(snapshot.expression))
    }

    /// Converts an expression that [`check_snapshot_type`] accepts to TIMESTAMP.
    pub(super) fn snapshot_as_timestamp(&self, expression: r::Expr) -> r::Expr {
        let r::Expr::Literal {
            has_explicit_type,
            ty: Type::String,
            ..
        } = expression
        else {
            return expression;
        };
        match value::fold_cast(&expression, &Type::Timestamp, self.fold_env()) {
            Ok(value) => r::Expr::literal_with(value, Type::Timestamp, has_explicit_type),
            Err(_) => r::Expr::cast(expression, Type::Timestamp),
        }
    }
}

/// Refuses a snapshot time that is neither a TIMESTAMP nor a string literal.
pub(super) fn check_snapshot_type(expression: &r::Expr, span: Span) -> Result<()> {
    match expression.ty() {
        Type::Timestamp => Ok(()),
        Type::String if matches!(expression, r::Expr::Literal { .. }) => Ok(()),
        ty => Err(Error::type_mismatch(
            span,
            format!(
                "FOR SYSTEM_TIME AS OF must be of type TIMESTAMP but was of type {}",
                ty.short_type_name(),
            ),
        )),
    }
}

fn snapshot_cast_to_timestamp(expression: &r::Expr) -> Option<r::Expr> {
    if *expression.ty() == Type::Timestamp {
        return Some(expression.clone());
    }
    if !types::explicit_cast_allowed(expression.ty(), &Type::Timestamp) {
        return None;
    }
    Some(r::Expr::cast(expression.clone(), Type::Timestamp))
}
