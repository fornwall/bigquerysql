use super::{Analyzer, Scope, types, value};
use crate::ast;
use crate::ast::visit::Visitable;
use crate::catalog::{CatalogError, SnapshotChecks, SnapshotEvaluation, TableSnapshot};
use crate::error::{Error, Result, Span};
use crate::resolved as r;
use crate::types::Type;

impl Analyzer<'_> {
    pub(super) fn preflight_query_snapshot_parameters(
        &mut self,
        root: ast::visit::Node<'_>,
        parameters: &ast::FunctionParameters,
    ) -> Result<()> {
        let relation_arguments = relation_arguments(parameters);
        let tables = root.catalog_table_paths(&relation_arguments);
        for (_, clause) in ast::catalog_paths::snapshots_in_written_order(&tables) {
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
            |enclosure| enclosure.query_snapshot = true,
            |analyzer| {
                analyzer.resolve_expr_in_clause(
                    "standalone expression",
                    &clause.expr,
                    &Scope::empty(),
                )
            },
        );
        self.function_arguments = function_arguments;
        expression
    }

    pub(super) fn resolve_query_for_system_time(
        &mut self,
        path: &ast::PathExpression,
        clause: &ast::ForVersionClause,
    ) -> Result<r::Expr> {
        self.reject_table_missed_by_prefetch(path)?;
        let expression = self.resolve_query_snapshot_expression(clause)?;
        self.read_table_snapshot_before_type(path, &expression, SnapshotChecks::TimeAndTable)?;
        self.table_snapshot_as_timestamp(expression, clause.expr.span())
    }

    pub(super) fn evaluate_query_snapshot_time(
        &mut self,
        path: &ast::PathExpression,
        clause: &ast::ForVersionClause,
    ) -> Result<()> {
        let expression = self.resolve_query_snapshot_expression(clause)?;
        self.read_table_snapshot_before_type(path, &expression, SnapshotChecks::TimeOnly)
    }

    pub(super) fn read_table_snapshot_before_type(
        &self,
        source: &ast::PathExpression,
        expression: &r::Expr,
        checks: SnapshotChecks,
    ) -> Result<()> {
        let table_name = source.written_path();
        crate::bigquery::time_travel::validate_snapshot_expression(&table_name, expression)?;
        let as_timestamp = snapshot_cast_to_timestamp(expression);
        let table_path = super::name_strs(source);
        let evaluation = self.catalog.read_table_snapshot(&TableSnapshot {
            written_path: &table_name,
            table_path: &table_path,
            expression,
            as_timestamp: as_timestamp.as_ref(),
            checks,
        });
        match evaluation {
            Ok(SnapshotEvaluation::NotEvaluated) if expression.is_null_literal() => {
                Err(crate::bigquery::time_travel::null_snapshot(&table_name))
            }
            Ok(SnapshotEvaluation::NotEvaluated | SnapshotEvaluation::Evaluated)
            | Err(CatalogError::NotFound) => match as_timestamp {
                Some(_) => Ok(()),
                None => Err(crate::bigquery::time_travel::invalid_snapshot_cast(
                    &table_name,
                    expression.ty(),
                )),
            },
            Err(CatalogError::Failed(message)) => Err(Error::from_catalog_failure(None, message)),
        }
    }

    pub(super) fn table_snapshot_as_timestamp(
        &mut self,
        expression: r::Expr,
        span: Span,
    ) -> Result<r::Expr> {
        if *expression.ty() == Type::Timestamp {
            return types::add_cast_or_convert_literal(
                expression,
                &Type::Timestamp,
                self.fold_env(),
                Some(span),
            );
        }
        if let r::Expr::Literal {
            has_explicit_type,
            ty: Type::String,
            ..
        } = expression
        {
            return Ok(
                match value::fold_cast(&expression, &Type::Timestamp, self.fold_env()) {
                    value::Folded::To(value) => r::Expr::Literal {
                        value,
                        ty: Type::Timestamp,
                        has_explicit_type,
                        float_literal_id: Default::default(),
                    },
                    _ => r::Expr::cast(expression, Type::Timestamp),
                },
            );
        }
        Err(snapshot_type_error(expression.ty(), span))
    }
}

pub(super) fn snapshot_type_error(ty: &Type, span: Span) -> Error {
    Error::type_mismatch(
        Some(span),
        format!(
            "FOR SYSTEM_TIME AS OF must be of type TIMESTAMP but was of type {}",
            ty.short_type_name(),
        ),
    )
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

pub(super) fn relation_arguments(parameters: &ast::FunctionParameters) -> Vec<&str> {
    parameters
        .parameters
        .iter()
        .filter(|parameter| super::ddl::function::is_table_parameter(parameter))
        .filter_map(|parameter| parameter.name.as_ref().map(ast::Identifier::as_str))
        .collect()
}
