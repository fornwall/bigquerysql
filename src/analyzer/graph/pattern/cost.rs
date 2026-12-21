use crate::ast;
use crate::error::{Error, Result, Span};
use crate::resolved as r;
use crate::types::Type;

use super::super::super::value::FoldEnv;
use super::super::super::{Analyzer, NamedColumn, types};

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
        let resolved = self.resolve_expr_in_clause("COST expression", cost, &scope)?;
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

    /// Gives the costs of a whole path the type their sum has.
    pub(super) fn widen_top_level_graph_path_costs(
        &self,
        path: &mut r::GraphPathScan,
    ) -> Result<()> {
        let sum_type = match path.path_cost.as_ref().map(|cost| &cost.cost_supertype) {
            Some(Type::Int32) => Type::Int64,
            Some(Type::Uint32) => Type::Uint64,
            Some(Type::Float32) => Type::Float64,
            _ => return Ok(()),
        };
        coerce_path_costs(path, &sum_type, self.fold_env())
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
            let Some(common) = types::common_supertype(&supertype, ty) else {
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

fn coerce_costs(scan: &mut r::Scan, supertype: &Type, env: FoldEnv<'_>) -> Result<()> {
    match scan {
        r::Scan::GraphEdge(edge) => {
            if let Some(cost) = edge.cost_expr.take() {
                edge.cost_expr = Some(types::add_cast_or_convert_literal(
                    cost, supertype, env, None,
                )?);
            }
        }
        r::Scan::GraphPath(path) => coerce_path_costs(path, supertype, env)?,
        _ => {}
    }
    Ok(())
}

fn coerce_path_costs(
    path: &mut r::GraphPathScan,
    supertype: &Type,
    env: FoldEnv<'_>,
) -> Result<()> {
    for child in &mut path.input_scan_list {
        coerce_costs(child, supertype, env)?;
    }
    if let Some(cost) = &mut path.path_cost {
        cost.cost_supertype = supertype.clone();
    }
    Ok(())
}
