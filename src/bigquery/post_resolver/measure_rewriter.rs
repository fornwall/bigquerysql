use super::*;
use crate::function::{BuiltinFunction as B, Function};
use crate::resolved::visit::Node;

use crate::bigquery::MEASURE_TYPE_REWRITER_REJECTIONS as SENTENCES;

const AGG_ARGUMENT: &str = SENTENCES[0];
const MATCH_RECOGNIZE_AGGREGATE: &str = SENTENCES[1];
const WITH_EXPRESSION: &str = SENTENCES[2];
const WITH_SCAN_DUPLICATE: &str = SENTENCES[3];
const SCALAR_SUBQUERY: &str = SENTENCES[4];

pub(super) fn unsupported_measure_use(stmt: &r::Statement) -> Result<()> {
    let root = Node::Statement(stmt);
    if !nodes_except_options(root).any(|node| is_agg(node.as_expr())) {
        return Ok(());
    }
    let mut stack = vec![root];
    let mut children = Vec::new();
    while let Some(node) = stack.pop() {
        if let Some(message) = unsupported(node) {
            return reject(message);
        }
        push_children_in_rewriter_order(node, &mut children);
        stack.extend(children.drain(..).rev());
    }
    Ok(())
}

fn unsupported(node: Node<'_>) -> Option<&'static str> {
    match node {
        Node::Expr(r::Expr::SubqueryExpr(subquery))
            if subquery.subquery_type == r::SubqueryType::Scalar
                && matches!(subquery.ty, Type::Measure(_)) =>
        {
            Some(SCALAR_SUBQUERY)
        }
        Node::Expr(r::Expr::AggregateFunctionCall(call))
            if is_agg_call(call)
                && !matches!(
                    call.args.as_slice(),
                    [r::Expr::ColumnRef { .. } | r::Expr::GetStructField { .. }]
                ) =>
        {
            Some(AGG_ARGUMENT)
        }
        Node::Expr(r::Expr::WithExpr(with)) if with.expr.ty().contains_measure() => {
            Some(WITH_EXPRESSION)
        }
        Node::Scan(r::Scan::With(with))
            if with
                .entries
                .iter()
                .any(|entry| repeats_a_column(entry.subquery.column_list())) =>
        {
            Some(WITH_SCAN_DUPLICATE)
        }
        Node::MeasureGroup(group)
            if group
                .aggregate_list
                .iter()
                .any(|computed| is_agg(Some(&computed.expr))) =>
        {
            Some(MATCH_RECOGNIZE_AGGREGATE)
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
