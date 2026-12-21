//! Preorder walks over a resolved statement that leave out its options and hints.

use crate::function::UserDefinedFunction;
use crate::resolved::{self as r, visit::Node};
use std::collections::HashSet;
use std::sync::Arc;

/// Which of the constructs few statements hold a statement does, so that a rule about one can
/// skip the statements without it.
#[derive(Default)]
pub(super) struct Contents {
    pub(super) option_or_hint: bool,
    pub(super) with: bool,
    pub(super) sample: bool,
    pub(super) pivot: bool,
    pub(super) grouping_sets: bool,
    pub(super) privacy_aggregate: bool,
    pub(super) join_condition: bool,
    pub(super) subquery: bool,
    pub(super) user_defined_call: bool,
}

impl Contents {
    pub(super) fn of(stmt: &r::Statement) -> Contents {
        let mut contents = Contents::default();
        let mut stack = vec![Node::Statement(stmt)];
        while let Some(node) = stack.pop() {
            match node {
                Node::ResolvedOption(_) => {
                    contents.option_or_hint = true;
                    continue;
                }
                Node::Scan(scan) => match scan {
                    r::Scan::With(_) | r::Scan::Recursive(_) => contents.with = true,
                    r::Scan::Sample(_) => contents.sample = true,
                    r::Scan::Pivot(_) => contents.pivot = true,
                    r::Scan::Join(join) => contents.join_condition |= join.join_expr.is_some(),
                    r::Scan::Aggregate(aggregate) => {
                        contents.grouping_sets |= !aggregate.base.grouping_set_list.is_empty();
                    }
                    r::Scan::DifferentialPrivacyAggregate(_)
                    | r::Scan::AggregationThresholdAggregate(_) => {
                        contents.privacy_aggregate = true;
                        contents.grouping_sets = true;
                    }
                    _ => {}
                },
                Node::MergeStmt(_) => contents.join_condition = true,
                Node::Expr(r::Expr::SubqueryExpr(_)) => contents.subquery = true,
                Node::Expr(expr) => {
                    contents.user_defined_call |= expr.user_defined_function().is_some();
                }
                _ => {}
            }
            node.children(&mut stack);
        }
        contents
    }
}

pub(super) fn push_children_except_options<'a>(node: Node<'a>, out: &mut Vec<Node<'a>>) {
    let from = out.len();
    node.children(out);
    out.extract_if(from.., |node| matches!(node, Node::ResolvedOption(_)))
        .for_each(drop);
}

pub(super) fn nodes_except_options(root: Node<'_>) -> impl Iterator<Item = Node<'_>> {
    let mut stack = vec![root];
    std::iter::from_fn(move || {
        let node = stack.pop()?;
        let from = stack.len();
        push_children_except_options(node, &mut stack);
        stack[from..].reverse();
        Some(node)
    })
}

/// The nodes of `stmt` and, if `follows_calls`, of the user-defined function bodies it calls,
/// each with whether it belongs to a called body.
pub(super) fn nodes_through_called_bodies(
    stmt: &r::Statement,
    follows_calls: bool,
) -> impl Iterator<Item = (Node<'_>, bool)> {
    let mut stack = vec![(Node::Statement(stmt), false)];
    let mut children = Vec::new();
    let mut functions = CalledFunctions::new();
    std::iter::from_fn(move || {
        let (node, in_a_called_body) = stack.pop()?;
        push_children_except_options(node, &mut children);
        stack.extend(
            children
                .drain(..)
                .rev()
                .map(|child| (child, in_a_called_body)),
        );
        if follows_calls
            && let Some(expr) = node.as_expr()
            && let Some(body) = called_body(expr, &mut functions)
        {
            stack.extend(body.rev().map(|node| (node, true)));
        }
        Some((node, in_a_called_body))
    })
}

/// The user-defined functions whose bodies a walk has read, each read once.
pub(super) type CalledFunctions = HashSet<*const dyn UserDefinedFunction>;

/// The body of the user-defined function `expr` calls, unless it is one of `functions`: the
/// aggregates an aggregate function computes, then the body expression.
pub(super) fn called_body<'a>(
    expr: &'a r::Expr,
    functions: &mut CalledFunctions,
) -> Option<impl DoubleEndedIterator<Item = Node<'a>>> {
    let function = expr.user_defined_function()?;
    if !functions.insert(Arc::as_ptr(function)) {
        return None;
    }
    let body = function.resolved_body()?;
    Some(
        body.aggregate_expression_list
            .iter()
            .map(Node::ComputedColumn)
            .chain(std::iter::once(Node::Expr(body.expr))),
    )
}
