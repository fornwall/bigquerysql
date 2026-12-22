use crate::ast;
use crate::error::Result;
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
        let resolved = self.resolve_expr_in("COST expression", cost, &scope)?;
        if resolved.is_null_literal() {
            reject!(cost.span(), "COST expression cannot be NULL literal");
        }
        if !resolved.ty().is_numeric() {
            reject!(cost.span(), "Cost expression must be a numerical type");
        }
        Ok(Some(resolved))
    }

    /// Brings the costs of a path's edges and subpaths to one type.
    pub(super) fn normalize_graph_path_costs(
        &self,
        scans: &mut [r::Scan],
    ) -> Result<Option<r::GraphPathCost>> {
        let costs = scans.iter().filter_map(|scan| match scan {
            r::Scan::GraphEdge(edge) => edge.cost_expr.as_ref().map(r::Expr::ty),
            r::Scan::GraphPath(path) => path.path_cost.as_ref().map(|cost| &cost.cost_supertype),
            _ => None,
        });
        let supertype = costs.cloned().reduce(|left, right| {
            types::common_supertype(&left, &right).expect("numeric types have a common supertype")
        });
        let Some(cost_supertype) = supertype else {
            return Ok(None);
        };
        coerce_costs(scans, &cost_supertype, self.fold_env())?;
        Ok(Some(r::GraphPathCost { cost_supertype }))
    }
}

fn coerce_costs(scans: &mut [r::Scan], supertype: &Type, env: FoldEnv<'_>) -> Result<()> {
    for scan in scans {
        match scan {
            r::Scan::GraphEdge(edge) => {
                if let Some(cost) = edge.cost_expr.take() {
                    let cost = types::add_cast_or_convert_literal(cost, supertype, env, None)?;
                    edge.cost_expr = Some(cost);
                }
            }
            r::Scan::GraphPath(path) => {
                if let Some(cost) = &mut path.path_cost {
                    cost.cost_supertype = supertype.clone();
                    coerce_costs(&mut path.input_scan_list, supertype, env)?;
                }
            }
            _ => {}
        }
    }
    Ok(())
}
