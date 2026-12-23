use super::{Analyzer, Scope, types, value};
use crate::ast;
use crate::ast::visit::Visitable;
use crate::bigquery::time_travel;
use crate::catalog::{CatalogError, SnapshotChecks, TableSnapshot};
use crate::error::{Error, Result, Span};
use crate::resolved as r;
use crate::types::Type;

/// A `FOR SYSTEM_TIME AS OF` expression that the catalog has accepted for its table.
pub(super) struct AcceptedSnapshot {
    pub(super) expression: r::Expr,
    as_timestamp: r::Expr,
}

impl AcceptedSnapshot {
    /// What the catalog accepted, for the table that it finds at `table_path`.
    pub(super) fn of_table<'a>(&'a self, table_path: &'a [&'a str]) -> TableSnapshot<'a> {
        TableSnapshot {
            table_path,
            expression: &self.expression,
            as_timestamp: Some(&self.as_timestamp),
            checks: SnapshotChecks::TimeAndTable,
        }
    }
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
                self.resolve_query_snapshot_expression(clause)?;
            }
        }
        Ok(())
    }

    fn resolve_query_snapshot_expression(
        &mut self,
        clause: &ast::ForVersionClause,
    ) -> Result<r::Expr> {
        let function_arguments = std::mem::take(&mut self.function_arguments);
        let expression = self.enclosed(
            |enclosing| enclosing.query_snapshot = true,
            |analyzer| {
                analyzer.in_request_time_zone(|analyzer| {
                    let scope = Scope::default();
                    analyzer.resolve_expr_in("standalone expression", &clause.expr, &scope)
                })
            },
        );
        self.function_arguments = function_arguments;
        expression
    }

    pub(super) fn resolve_query_for_system_time(
        &mut self,
        path: &ast::PathExpression,
        clause: &ast::ForVersionClause,
    ) -> Result<Box<AcceptedSnapshot>> {
        self.reject_table_missed_by_prefetch(path)?;
        let expression = self.resolve_query_snapshot_expression(clause)?;
        let snapshot =
            self.read_table_snapshot_before_type(path, expression, SnapshotChecks::TimeAndTable)?;
        check_snapshot_type(&snapshot.expression, clause.expr.span())?;
        Ok(Box::new(snapshot))
    }

    pub(super) fn evaluate_query_snapshot_time(
        &mut self,
        path: &ast::PathExpression,
        clause: &ast::ForVersionClause,
    ) -> Result<()> {
        let expression = self.resolve_query_snapshot_expression(clause)?;
        self.read_table_snapshot_before_type(path, expression, SnapshotChecks::TimeOnly)?;
        Ok(())
    }

    pub(super) fn read_table_snapshot_before_type(
        &self,
        source: &ast::PathExpression,
        expression: r::Expr,
        checks: SnapshotChecks,
    ) -> Result<AcceptedSnapshot> {
        let table_name = source.to_string();
        time_travel::check_snapshot_expression(&expression, |reason| {
            time_travel::table_snapshot_failed_to_evaluate(reason, &table_name)
        })?;
        let as_timestamp = snapshot_cast_to_timestamp(&expression);
        let checked = self.catalog.read_table_snapshot(&TableSnapshot {
            table_path: &self.table_lookup_path(source)?,
            expression: &expression,
            as_timestamp: as_timestamp.as_ref(),
            checks,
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
        Ok(AcceptedSnapshot {
            expression,
            as_timestamp,
        })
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
