//! Preorder walks over a resolved statement that leave out its options and hints.

use super::join_predicate::join_condition;
use super::simplified::is_a_full_join;
use crate::descendants::Descendants;
use crate::function::{BuiltinFunction, UserDefinedFunction};
use crate::resolved::{
    self as r,
    visit::{Node, Visitable as _},
};
use std::sync::Arc;

/// Which of the constructs few statements hold a statement does, so that a rule about one can
/// skip the statements without it.
#[derive(Default)]
pub(super) struct Contents {
    pub(super) option_or_hint: bool,
    /// A recursive query, or an option with a computed value, which can hold one.
    pub(super) recursive_query: bool,
    pub(super) sample: bool,
    pub(super) pivot: bool,
    pub(super) match_recognize: bool,
    pub(super) grouping_sets: bool,
    pub(super) join_condition: bool,
    pub(super) full_join: bool,
    /// An expression subquery, or a `WITH` expression.
    pub(super) subquery: bool,
    pub(super) user_defined_call: bool,
    pub(super) builtin_table_function: bool,
    pub(super) secure_context: bool,
}

impl Contents {
    pub(super) fn of(stmt: &r::Statement) -> Contents {
        let mut contents = Contents::default();
        let mut nodes = stmt.descendants();
        while let Some(node) = nodes.next() {
            match node {
                Node::ResolvedOption(option) => {
                    contents.option_or_hint = true;
                    contents.recursive_query |= option.value.as_literal().is_none();
                    nodes.skip_children();
                }
                Node::Scan(r::Scan::Join(_)) | Node::MergeStmt(_) => {
                    contents.join_condition |= join_condition(node).is_some();
                    contents.full_join |= is_a_full_join(node);
                }
                Node::Scan(scan) => match scan {
                    r::Scan::With(with) => contents.recursive_query |= with.recursive,
                    r::Scan::Recursive(_) => contents.recursive_query = true,
                    r::Scan::Sample(_) => contents.sample = true,
                    r::Scan::Pivot(_) => contents.pivot = true,
                    r::Scan::MatchRecognize(_) => contents.match_recognize = true,
                    r::Scan::Tvf(tvf) => {
                        contents.builtin_table_function |= matches!(
                            tvf.tvf,
                            r::TableValuedFunctionIdentity::Builtin(_)
                                | r::TableValuedFunctionIdentity::Prefixed(_)
                        );
                    }
                    scan => {
                        contents.grouping_sets |= scan
                            .aggregate_base()
                            .is_some_and(|base| !base.grouping_set_list.is_empty());
                    }
                },
                Node::Expr(r::Expr::SubqueryExpr(_) | r::Expr::WithExpr(_)) => {
                    contents.subquery = true;
                }
                Node::Expr(expr) => {
                    contents.user_defined_call |= expr.user_defined_function().is_some();
                    contents.secure_context |= matches!(
                        expr.as_builtin_call(),
                        Some((BuiltinFunction::SecureContext, _))
                    );
                }
                _ => {}
            }
        }
        contents
    }
}

/// Appends the direct children of `node` to `out` but its options and hints.
pub(super) fn push_children_except_options<'a>(node: Node<'a>, out: &mut Vec<Node<'a>>) {
    let from = out.len();
    node.children(out);
    out.extract_if(from.., |child| matches!(child, Node::ResolvedOption(_)))
        .for_each(drop);
}

pub(super) fn nodes_except_options(root: Node<'_>) -> Descendants<Node<'_>> {
    Descendants::new(root, push_children_except_options)
}

/// The nodes of `root` and of the user-defined function bodies it calls, each with whether it
/// belongs to a called body.
pub(super) fn nodes_through_called_bodies(
    root: Node<'_>,
) -> impl Iterator<Item = (Node<'_>, bool)> {
    let mut stack = vec![(root, false)];
    let mut children = Vec::new();
    let mut functions = CalledFunctions::default();
    std::iter::from_fn(move || {
        let (node, in_a_called_body) = stack.pop()?;
        push_children_except_options(node, &mut children);
        stack.extend(
            children
                .drain(..)
                .rev()
                .map(|child| (child, in_a_called_body)),
        );
        if let Some(expr) = node.as_expr()
            && let Some(body) = called_body(expr, &mut functions)
        {
            stack.extend(body.rev().map(|node| (node, true)));
        }
        Some((node, in_a_called_body))
    })
}

/// The query that `reference` reads, one of `entries`, whose names are unique in a statement.
pub(super) fn entry_read<'a>(
    reference: &r::WithRefScan,
    entries: &[&'a r::WithEntry],
) -> Option<&'a r::Scan> {
    let mut entries = entries.iter();
    let entry = entries.find(|entry| entry.name == reference.with_query_name)?;
    Some(&entry.subquery)
}

/// The user-defined functions whose bodies a walk has read, each read once.
pub(super) type CalledFunctions = Vec<*const dyn UserDefinedFunction>;

/// The body of the user-defined function `expr` calls, unless it is one of `functions`.
pub(super) fn called_body<'a>(
    expr: &'a r::Expr,
    functions: &mut CalledFunctions,
) -> Option<impl DoubleEndedIterator<Item = Node<'a>>> {
    let function = expr.user_defined_function()?;
    let address = Arc::as_ptr(function);
    if functions
        .iter()
        .any(|read| std::ptr::addr_eq(*read, address))
    {
        return None;
    }
    functions.push(address);
    Some(function.resolved_body()?.nodes())
}
