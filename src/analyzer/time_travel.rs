use super::{Analyzer, ExprContext, Scope, types, value};
use crate::ast;
use crate::ast::visit::Visitable;
use crate::catalog::{CatalogError, SnapshotReading, TableSnapshot, TableSnapshotReading};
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
        let enclosing = std::mem::replace(&mut self.resolving_query_snapshot, true);
        let function_arguments = std::mem::take(&mut self.function_arguments);
        let expression = self
            .in_context(ExprContext::clause("standalone expression"), |analyzer| {
                analyzer.resolve_expr(&clause.expr, &Scope::empty())
            });
        self.resolving_query_snapshot = enclosing;
        self.function_arguments = function_arguments;
        expression
    }

    pub(super) fn resolve_query_for_system_time(
        &mut self,
        path: &ast::PathExpression,
        clause: &ast::ForVersionClause,
    ) -> Result<r::Expr> {
        self.refuse_a_table_left_out_of_the_prefetch(path)?;
        let expression = self.resolve_query_snapshot_expression(clause)?;
        self.read_a_table_snapshot_before_its_type(
            path,
            &expression,
            SnapshotReading::TimeAndTable,
        )?;
        self.a_table_snapshot_read_as_a_timestamp(expression, clause.expr.span())
    }

    pub(super) fn evaluate_a_query_snapshot_time(
        &mut self,
        path: &ast::PathExpression,
        clause: &ast::ForVersionClause,
    ) -> Result<()> {
        let expression = self.resolve_query_snapshot_expression(clause)?;
        self.read_a_table_snapshot_before_its_type(path, &expression, SnapshotReading::TimeOnly)
    }

    pub(super) fn read_a_table_snapshot_before_its_type(
        &self,
        source: &ast::PathExpression,
        expression: &r::Expr,
        reading: SnapshotReading,
    ) -> Result<()> {
        let written = source.written_path();
        crate::product::time_travel::validate_snapshot_expression(&written, expression)?;
        let as_timestamp = a_snapshot_cast_to_timestamp(expression);
        let table_path = super::name_strs(source);
        let reading = self.catalog.read_table_snapshot(&TableSnapshot {
            written_path: &written,
            table_path: &table_path,
            expression,
            as_timestamp: as_timestamp.as_ref(),
            reading,
        });
        match reading {
            Ok(TableSnapshotReading::NotEvaluated) if expression.is_null_literal() => {
                Err(crate::product::time_travel::null_snapshot(&written))
            }
            Ok(TableSnapshotReading::NotEvaluated | TableSnapshotReading::Evaluated)
            | Err(CatalogError::NotFound) => match as_timestamp {
                Some(_) => Ok(()),
                None => Err(crate::product::time_travel::invalid_snapshot_cast(
                    &written,
                    expression.ty(),
                )),
            },
            Err(CatalogError::Failed(message)) => Err(Error::from_catalog_failure(None, message)),
        }
    }

    pub(super) fn a_table_snapshot_read_as_a_timestamp(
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
            has_explicit_type, ..
        } = &expression
            && *expression.ty() == Type::String
        {
            if let value::Folded::To(value) =
                value::fold_cast(&expression, &Type::Timestamp, self.fold_env())
            {
                return Ok(r::Expr::Literal {
                    value,
                    ty: Type::Timestamp,
                    has_explicit_type: *has_explicit_type,
                    float_literal_id: Default::default(),
                });
            }
            return Ok(r::Expr::cast(expression, Type::Timestamp));
        }
        Err(a_snapshot_the_service_reads_for_its_type(
            expression.ty(),
            span,
        ))
    }
}

pub(super) fn a_snapshot_the_service_reads_for_its_type(ty: &Type, span: Span) -> Error {
    Error::type_mismatch(
        Some(span),
        format!(
            "FOR SYSTEM_TIME AS OF must be of type TIMESTAMP but was of type {}",
            ty.short_type_name(),
        ),
    )
}

fn a_snapshot_cast_to_timestamp(expression: &r::Expr) -> Option<r::Expr> {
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
        .filter_map(|parameter| {
            if matches!(
                parameter.ty,
                ast::FunctionParameterType::Table(_)
                    | ast::FunctionParameterType::Templated(ast::TemplatedParameterType {
                        kind: ast::TemplatedTypeKind::AnyTable,
                        ..
                    })
            ) {
                parameter.name.as_ref().map(ast::Identifier::as_str)
            } else {
                None
            }
        })
        .collect()
}
