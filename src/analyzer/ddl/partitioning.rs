use crate::analyzer::scope::shared_names;
use crate::analyzer::{Analyzer, ExprContext, NamedColumn, PartitioningClause, Scope, types};
use crate::ast;
use crate::error::{Error, Result};
use crate::resolved as r;
use crate::types::Type;

impl Analyzer<'_> {
    pub(in crate::analyzer) fn resolve_partition_and_cluster(
        &mut self,
        partition_by: Option<&ast::PartitionBy>,
        cluster_by: Option<&ast::ClusterBy>,
        columns: &[r::ColumnDefinition],
        pseudo_columns: &[r::ResolvedColumn],
    ) -> Result<(Vec<r::Expr>, Vec<r::Expr>)> {
        if partition_by.is_none() && cluster_by.is_none() {
            return Ok((Vec::new(), Vec::new()));
        }
        let scope = Scope {
            columns: shared_names(
                columns
                    .iter()
                    .map(|definition| {
                        NamedColumn::explicit(definition.name.as_str(), definition.column.clone())
                    })
                    .collect(),
            ),
            pseudo_columns: shared_names(
                pseudo_columns
                    .iter()
                    .cloned()
                    .map(NamedColumn::implicit_of)
                    .collect(),
            ),
            ..Scope::empty()
        };
        let partition_by_list = match partition_by {
            None => Vec::new(),
            Some(pb) => {
                self.resolve_partitioning(&pb.exprs, PartitioningClause::PartitionBy, &scope)?
            }
        };
        let cluster_by_list = match cluster_by {
            None => Vec::new(),
            Some(cb) => {
                self.resolve_partitioning(&cb.exprs, PartitioningClause::ClusterBy, &scope)?
            }
        };
        Ok((partition_by_list, cluster_by_list))
    }

    pub(in crate::analyzer) fn resolve_partitioning(
        &mut self,
        exprs: &[ast::Expr],
        clause: PartitioningClause,
        scope: &Scope,
    ) -> Result<Vec<r::Expr>> {
        let clause_name = clause.name();
        let mut out = Vec::with_capacity(exprs.len());
        for expr in exprs {
            let resolved = self.enclosed(
                |enclosure| enclosure.partitioning = Some(clause),
                |a| {
                    a.in_context(ExprContext::clause(clause_name), |a| {
                        a.resolve_expr(expr, scope)
                    })
                },
            )?;
            if matches!(resolved.ty(), Type::Float32 | Type::Float64) {
                return Err(Error::type_mismatch(
                    Some(expr.span()),
                    format!("{clause_name} expression may not be a floating point type"),
                ));
            }
            let geography_clustering =
                clause == PartitioningClause::ClusterBy && matches!(resolved.ty(), Type::Geography);
            if !geography_clustering
                && let Some(what) = types::ungroupable_description(resolved.ty())
            {
                return Err(Error::type_mismatch(
                    Some(expr.span()),
                    format!("{clause_name} expression must be groupable, but type is {what}"),
                ));
            }
            if is_constant_expression(&resolved) {
                return Err(Error::invalid_clause_argument(
                    Some(expr.span()),
                    format!("{clause_name} expression must not be constant"),
                ));
            }
            out.push(resolved);
        }
        Ok(out)
    }
}

pub(crate) fn is_constant_expression(expr: &r::Expr) -> bool {
    match expr {
        r::Expr::Literal { .. }
        | r::Expr::Parameter { .. }
        | r::Expr::Constant { .. }
        | r::Expr::SystemVariable { .. }
        | r::Expr::CatalogColumnRef { .. }
        | r::Expr::ArgumentRef { .. } => true,
        r::Expr::ColumnRef { .. }
        | r::Expr::AggregateFunctionCall(_)
        | r::Expr::ArrayAggregate(_)
        | r::Expr::AnalyticFunctionCall(_)
        | r::Expr::WithExpr(_)
        | r::Expr::SubqueryExpr(_) => false,
        r::Expr::FunctionCall { function, args, .. } => {
            !function.is_volatile() && args.iter().all(is_constant_expression)
        }
        r::Expr::MakeStruct { fields, .. } => fields.iter().all(is_constant_expression),
        r::Expr::MakeProto { fields, .. } => fields
            .iter()
            .all(|field| is_constant_expression(&field.expr)),
        r::Expr::Cast { expr, .. }
        | r::Expr::GetStructField { expr, .. }
        | r::Expr::GetProtoField { expr, .. }
        | r::Expr::GetJsonField { expr, .. } => is_constant_expression(expr),
        r::Expr::GraphGetElementProperty(_) => false,
    }
}
