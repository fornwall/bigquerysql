use super::*;
use crate::descendants::Descendants;
use crate::function::{BuiltinFunction as B, Function};
use crate::resolved::visit::Node;

/// The measures BigQuery cannot rewrite, which it reports once a statement calls AGG.
pub(super) fn unsupported_measure_use(stmt: &r::Statement) -> Result<()> {
    let root = Node::Statement(stmt);
    if !nodes_except_options(root).any(|node| is_agg(node.as_expr())) {
        return Ok(());
    }
    Descendants::new(root, push_children_in_rewriter_order)
        .find_map(unsupported)
        .map_or(Ok(()), |message| reject!("{message}"))
}

fn unsupported(node: Node<'_>) -> Option<&'static str> {
    match node {
        Node::Expr(r::Expr::SubqueryExpr(subquery))
            if subquery.subquery_type == r::SubqueryType::Scalar
                && matches!(subquery.ty, Type::Measure(_)) =>
        {
            Some(
                "Measure type rewriter does not support scalar subqueries that emit measure \
                 columns",
            )
        }
        Node::Expr(r::Expr::AggregateFunctionCall(call))
            if is_agg_call(call)
                && !matches!(
                    call.args.as_slice(),
                    [r::Expr::ColumnRef { .. }
                        | r::Expr::GetStructField { .. }
                        | r::Expr::CatalogColumnRef { .. }]
                ) =>
        {
            Some(
                "Measure type rewriter expects argument to AGG function to be a direct column \
                 reference or a struct field access resolving to measure, or a row field access \
                 resolving to measure",
            )
        }
        Node::Expr(r::Expr::WithExpr(with)) if with.expr.ty().contains_measure() => {
            Some("Measure type rewriter does not support WITH expressions emitting a measure type")
        }
        Node::Scan(r::Scan::With(with))
            if with
                .entries
                .iter()
                .any(|entry| repeats_a_column(entry.subquery.column_list())) =>
        {
            Some(
                "Measure type rewriter does not support WITH scans emitting duplicate measure \
                 columns",
            )
        }
        Node::MeasureGroup(group)
            if group
                .aggregate_list
                .iter()
                .any(|computed| is_agg(Some(&computed.expr))) =>
        {
            Some(
                "Measure type rewriter does not support aggregating measures in a MATCH_RECOGNIZE \
                 scan",
            )
        }
        _ => None,
    }
}

fn push_children_in_rewriter_order<'a>(node: Node<'a>, out: &mut Vec<Node<'a>>) {
    let from = out.len();
    push_children_except_options(node, out);
    if let Some(r::Scan::Project(project)) = node.as_scan() {
        let input: &r::Scan = &project.input;
        if let Some(at) = out[from..].iter().position(|child| {
            child
                .as_scan()
                .is_some_and(|scan| std::ptr::eq(scan, input))
        }) {
            let input = out.remove(from + at);
            out.push(input);
        }
    }
}

fn is_agg(expr: Option<&r::Expr>) -> bool {
    matches!(expr, Some(r::Expr::AggregateFunctionCall(call)) if is_agg_call(call))
}

fn is_agg_call(call: &r::AggregateCall) -> bool {
    matches!(call.function, Function::Builtin(B::Agg))
}

fn repeats_a_column(columns: &[r::ResolvedColumn]) -> bool {
    let mut seen = std::collections::HashSet::new();
    columns.iter().any(|column| !seen.insert(column.id))
}
