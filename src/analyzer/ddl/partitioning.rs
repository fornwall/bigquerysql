use crate::analyzer::scope::shared_names;
use crate::analyzer::{Analyzer, NamedColumn, Scope, types};
use crate::ast;
use crate::error::{Error, Result};
use crate::resolved as r;
use crate::types::Type;

const CLUSTER_BY: &str = "CLUSTER BY";

/// The names that the clauses for the layout of a table see.
pub(super) fn layout_scope<'d>(
    columns: impl IntoIterator<Item = &'d r::ColumnDefinition>,
    pseudo_columns: &[r::ResolvedColumn],
) -> Scope {
    let explicit = |definition: &r::ColumnDefinition| {
        NamedColumn::explicit(definition.name.as_str(), definition.column.clone())
    };
    Scope {
        columns: shared_names(columns.into_iter().map(explicit)),
        pseudo_columns: shared_names(pseudo_columns.iter().cloned().map(NamedColumn::implicit_of)),
        ..Scope::default()
    }
}

impl Analyzer<'_> {
    pub(super) fn resolve_loaded_partitions(
        &mut self,
        clause: &ast::AuxLoadDataPartitionsClause,
        scope: &Scope,
    ) -> Result<r::LoadedPartitions> {
        let filter = self.resolve_expr_in("PARTITIONS clause", &clause.filter, scope)?;
        if *filter.ty() != Type::Bool {
            reject!(
                clause.filter.span(),
                "PARTITIONS expects a boolean expression"
            );
        }
        Ok(r::LoadedPartitions {
            is_overwrite: clause.is_overwrite,
            filter,
        })
    }

    pub(super) fn resolve_partition_and_cluster(
        &mut self,
        partition_by: Option<&ast::PartitionBy>,
        cluster_by: Option<&ast::ClusterBy>,
        scope: &Scope,
    ) -> Result<(Vec<r::Expr>, Vec<r::Expr>)> {
        let partition_by_list = self.resolve_partitioning(
            partition_by.map_or(&[], |clause| &clause.exprs),
            "PARTITION BY",
            scope,
        )?;
        let cluster_by_list = self.resolve_partitioning(
            cluster_by.map_or(&[], |clause| &clause.exprs),
            CLUSTER_BY,
            scope,
        )?;
        Ok((partition_by_list, cluster_by_list))
    }

    pub(crate) fn resolve_partitioning(
        &mut self,
        exprs: &[ast::Expr],
        clause: &'static str,
        scope: &Scope,
    ) -> Result<Vec<r::Expr>> {
        let mut out = Vec::with_capacity(exprs.len());
        for expr in exprs {
            let resolved = self.enclosed(
                |enclosing| enclosing.partitioning = Some(clause),
                |a| a.resolve_expr_in(clause, expr, scope),
            )?;
            if *resolved.ty() == Type::Float64 {
                return Err(Error::type_mismatch(
                    expr.span(),
                    format!("{clause} expression may not be a floating point type"),
                ));
            }
            let geography_clustering =
                clause == CLUSTER_BY && matches!(resolved.ty(), Type::Geography);
            if !geography_clustering
                && let Some(what) = types::ungroupable_description(resolved.ty())
            {
                return Err(Error::type_mismatch(
                    expr.span(),
                    format!("{clause} expression must be groupable, but type is {what}"),
                ));
            }
            if is_constant_expression(&resolved) {
                reject!(expr.span(), "{clause} expression must not be constant");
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
        r::Expr::Cast { expr, .. }
        | r::Expr::GetStructField { expr, .. }
        | r::Expr::GetJsonField { expr, .. } => is_constant_expression(expr),
        r::Expr::GraphGetElementProperty(_) => false,
    }
}
