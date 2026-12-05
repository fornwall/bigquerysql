use crate::ast;
use crate::error::{Error, Result, Span};
use crate::resolved as r;
use crate::types::Type;

use super::super::super::{Analyzer, ExprContext, NamedColumn, types};

impl Analyzer<'_> {
    pub(super) fn resolve_graph_edge_cost(
        &mut self,
        cost: Option<&ast::Expr>,
        element: &NamedColumn,
        working_names: &[NamedColumn],
    ) -> Result<Option<r::Expr>> {
        let Some(cost) = cost else {
            return Ok(None);
        };
        let scope = self.graph_pattern_filter_scope(std::slice::from_ref(element), working_names);
        let resolved = self.in_context(ExprContext::clause("COST expression"), |analyzer| {
            analyzer.resolve_expr(cost, &scope)
        })?;
        if resolved.is_null_literal() {
            return Err(Error::invalid_clause(
                Some(cost.span()),
                "COST expression cannot be NULL literal",
            ));
        }
        if !resolved.ty().is_numeric() {
            return Err(Error::invalid_clause(
                Some(cost.span()),
                "Cost expression must be a numerical type",
            ));
        }
        Ok(Some(resolved))
    }

    pub(super) fn widen_top_level_graph_path_costs(&self, scan: &mut r::Scan) -> Result<()> {
        let r::Scan::GraphPath(path) = &*scan else {
            return Ok(());
        };
        let Some(widened) = path
            .path_cost
            .as_ref()
            .and_then(|cost| widened_like_sum(&cost.cost_supertype))
        else {
            return Ok(());
        };
        coerce_costs(scan, &widened, self.fold_env())
    }

    pub(super) fn normalize_graph_path_costs(
        &self,
        scans: &mut [r::Scan],
        span: Span,
    ) -> Result<Option<r::GraphPathCost>> {
        let mut cost_types = Vec::new();
        for scan in scans.iter() {
            collect_cost_types(scan, &mut cost_types);
        }
        let Some(mut supertype) = cost_types.first().cloned() else {
            return Ok(None);
        };
        for ty in &cost_types[1..] {
            let Some(common) = types::common_supertype(&supertype, ty)? else {
                return Err(Error::invalid_clause(
                    Some(span),
                    format!(
                        "Edge cost expressions have no valid supertype. Consider adding explicit \
                         CASTs to the cost expressions. Found types: {supertype}, {ty}"
                    ),
                ));
            };
            supertype = common;
        }
        for scan in scans {
            coerce_costs(scan, &supertype, self.fold_env())?;
        }
        Ok(Some(r::GraphPathCost {
            cost_supertype: supertype,
        }))
    }
}

fn widened_like_sum(supertype: &Type) -> Option<Type> {
    match supertype {
        Type::Int32 => Some(Type::Int64),
        Type::Uint32 => Some(Type::Uint64),
        Type::Float32 => Some(Type::Float64),
        _ => None,
    }
}

pub(super) fn has_edge_cost(scan: &r::Scan) -> bool {
    let mut cost_types = Vec::new();
    collect_cost_types(scan, &mut cost_types);
    !cost_types.is_empty()
}

fn collect_cost_types(scan: &r::Scan, out: &mut Vec<Type>) {
    match scan {
        r::Scan::GraphEdge(edge) => {
            if let Some(cost) = &edge.cost_expr {
                out.push(cost.ty().clone());
            }
        }
        r::Scan::GraphPath(path) => {
            for child in &path.input_scan_list {
                collect_cost_types(child, out);
            }
        }
        _ => {}
    }
}

fn coerce_costs(
    scan: &mut r::Scan,
    supertype: &Type,
    env: super::super::super::value::FoldEnv<'_>,
) -> Result<()> {
    match scan {
        r::Scan::GraphEdge(edge) => {
            if let Some(cost) = edge.cost_expr.take() {
                edge.cost_expr = Some(types::add_cast_or_convert_literal(
                    cost, supertype, env, None,
                )?);
            }
        }
        r::Scan::GraphPath(path) => {
            for child in &mut path.input_scan_list {
                coerce_costs(child, supertype, env)?;
            }
            if path.path_cost.is_some() {
                path.path_cost = Some(r::GraphPathCost {
                    cost_supertype: supertype.clone(),
                });
            }
        }
        _ => {}
    }
    Ok(())
}
