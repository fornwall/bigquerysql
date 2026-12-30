//! What the result of a statement reads. BigQuery drops the rest before it checks some rules.

use super::walk::entry_read;
use super::*;
use crate::analyzer::{ColumnIdSet, referenced_column_ids};
use crate::function::UserDefinedFunction;
use std::sync::Arc;

/// Where an expression is computed.
pub(super) struct Location<'a> {
    with_entry: Option<&'a str>,
    /// The computed columns it is part of.
    columns: Vec<usize>,
}

impl<'a> Location<'a> {
    pub(super) fn of(ancestors: &[Node<'a>]) -> Self {
        Location {
            with_entry: enclosing_with_entry(ancestors),
            columns: computed_columns(ancestors).collect(),
        }
    }

    pub(super) fn is_in_a_with_entry(&self) -> bool {
        self.with_entry.is_some()
    }
}

fn enclosing_with_entry<'a>(ancestors: &[Node<'a>]) -> Option<&'a str> {
    ancestors.iter().rev().find_map(|node| match node {
        Node::WithEntry(entry) => Some(entry.name.as_str()),
        _ => None,
    })
}

fn computed_columns(ancestors: &[Node<'_>]) -> impl Iterator<Item = usize> {
    ancestors.iter().filter_map(|node| match node {
        Node::ComputedColumn(computed) => Some(computed.column.id),
        _ => None,
    })
}

/// Which queries of a statement may return one row, once the `WITH` entries that they read are read.
#[derive(Default)]
pub(super) struct RowCounts<'a> {
    entries_of_other_counts: Vec<&'a str>,
}

impl<'a> RowCounts<'a> {
    pub(super) fn read(&mut self, entry: &'a r::WithEntry) {
        if !self.may_be_one(&entry.subquery) {
            self.entries_of_other_counts.push(&entry.name);
        }
    }

    pub(super) fn may_be_one(&self, query: &r::Scan) -> bool {
        let mut inputs = vec![query];
        while let Some(scan) = inputs.pop() {
            match scan {
                r::Scan::Aggregate(aggregate)
                    if aggregate.base.group_by_list.is_empty()
                        && aggregate.base.grouping_set_list.is_empty() => {}
                r::Scan::Aggregate(aggregate) => inputs.push(&aggregate.input),
                r::Scan::Project(project) => inputs.push(&project.input),
                r::Scan::Analytic(analytic) => inputs.push(&analytic.input),
                r::Scan::OrderBy(order_by) => inputs.push(&order_by.input),
                r::Scan::LimitOffset(limit) => inputs.push(&limit.input),
                r::Scan::With(with) => inputs.push(&with.query),
                r::Scan::Join(join) => inputs.extend([&*join.left, &*join.right]),
                r::Scan::WithRef(with_ref)
                    if (self.entries_of_other_counts).contains(&&*with_ref.with_query_name) =>
                {
                    return false;
                }
                r::Scan::Table(_)
                | r::Scan::Array(_)
                | r::Scan::Filter(_)
                | r::Scan::SetOperation(_) => return false,
                _ => {}
            }
        }
        true
    }
}

pub(super) struct Liveness<'a> {
    live_entries: Vec<&'a str>,
    /// The columns read if the query they are in is.
    read: ColumnIdSet,
    /// Whether an expression outside of every subquery fails if a subquery in it returns several
    /// rows.
    may_fail: bool,
}

/// The functions that a statement calls, each with whether its body
/// [may fail](Liveness::may_fail).
type Bodies = Vec<(*const dyn UserDefinedFunction, bool)>;

impl<'a> Liveness<'a> {
    /// Calls `on_exit` for each node of `stmt` after its children, with its ancestors.
    pub(super) fn of(
        stmt: &'a r::Statement,
        on_exit: &mut dyn FnMut(Node<'a>, &[Node<'a>]),
    ) -> Self {
        Self::of_roots(&[Node::Statement(stmt)], on_exit)
    }

    /// As [`of`](Self::of) for the nodes of a statement or of a function's body.
    pub(super) fn of_roots(
        roots: &[Node<'a>],
        on_exit: &mut dyn FnMut(Node<'a>, &[Node<'a>]),
    ) -> Self {
        Self::walk(roots, on_exit, &mut Vec::new())
    }

    fn walk(
        roots: &[Node<'a>],
        on_exit: &mut dyn FnMut(Node<'a>, &[Node<'a>]),
        bodies: &mut Bodies,
    ) -> Self {
        let mut read = ColumnIdSet::default();
        for root in roots {
            referenced_column_ids(*root, &mut read);
        }
        let mut may_fail = false;
        let mut entries = Vec::new();
        let mut row_counts = RowCounts::default();
        // Each `WITH` entry read, with the entry that reads it.
        let mut references = Vec::new();
        // Each column that copies another, with that one.
        let mut copies = Vec::new();
        let mut stack: Vec<_> = roots.iter().rev().map(|root| (*root, false)).collect();
        let mut children = Vec::new();
        let mut ancestors = Vec::new();
        while let Some((node, leaving)) = stack.pop() {
            if !leaving {
                stack.push((node, true));
                ancestors.push(node);
                push_children_except_options(node, &mut children);
                stack.extend(children.drain(..).rev().map(|child| (child, false)));
                continue;
            }
            ancestors.pop();
            on_exit(node, &ancestors);
            // BigQuery computes a column that nothing reads if that may fail because a subquery
            // returns several rows, in the body of a function too (dry runs of 2026-12-29).
            let takes_one_row = match node {
                Node::Expr(r::Expr::SubqueryExpr(subquery)) => {
                    subquery.subquery_type == r::SubqueryType::Scalar
                        && !row_counts.may_be_one(&subquery.subquery)
                }
                Node::Expr(expr) => (expr.user_defined_function())
                    .is_some_and(|function| body_may_fail(function, bodies)),
                _ => false,
            };
            if takes_one_row {
                let is_a_subquery =
                    |node: &Node<'_>| matches!(node, Node::Expr(r::Expr::SubqueryExpr(_)));
                let block = ancestors.iter().rposition(is_a_subquery);
                may_fail |= block.is_none();
                read.extend(computed_columns(&ancestors[block.unwrap_or(0)..]));
            }
            match node {
                Node::WithEntry(entry) => {
                    row_counts.read(entry);
                    entries.push(entry);
                }
                Node::Expr(r::Expr::SubqueryExpr(subquery)) => {
                    let query = &subquery.subquery;
                    if subquery.subquery_type != r::SubqueryType::Exists {
                        read.extend(ids(query.column_list()));
                    }
                }
                Node::Scan(r::Scan::WithRef(reference)) => {
                    let name = reference.with_query_name.as_str();
                    references.push((name, enclosing_with_entry(&ancestors)));
                    if let Some(query) = entry_read(reference, &entries) {
                        copies.extend(ids(&reference.column_list).zip(ids(query.column_list())));
                    }
                }
                Node::Scan(r::Scan::SetOperation(set)) => {
                    for input in &set.input_item_list {
                        let inputs = ids(&input.output_column_list);
                        if set.op_type == r::SetOperationType::UnionAll {
                            copies.extend(ids(&set.column_list).zip(inputs));
                        } else {
                            read.extend(inputs);
                        }
                    }
                }
                Node::Scan(r::Scan::Recursive(query)) => {
                    for input in [&query.non_recursive_term, &query.recursive_term] {
                        read.extend(ids(&input.output_column_list));
                    }
                }
                Node::Scan(scan) => {
                    let keys = scan.aggregate_base().map(|base| &base.group_by_list);
                    read.extend(keys.into_iter().flatten().map(|key| key.column.id));
                }
                _ => {}
            }
        }
        // A tree holds what is read before what reads it.
        let mut live_entries = Vec::new();
        for (name, reader) in references.into_iter().rev() {
            if reader.is_none_or(|reader| live_entries.contains(&reader)) {
                live_entries.push(name);
            }
        }
        for (copy, column) in copies.into_iter().rev() {
            if read.contains(copy) {
                read.insert(column);
            }
        }
        Liveness {
            live_entries,
            read,
            may_fail,
        }
    }

    pub(super) fn reads(&self, location: &Location<'_>) -> bool {
        (location.with_entry).is_none_or(|entry| self.live_entries.contains(&entry))
            && location.columns.iter().all(|id| self.read.contains(*id))
    }
}

fn body_may_fail(function: &Arc<dyn UserDefinedFunction>, bodies: &mut Bodies) -> bool {
    let address = Arc::as_ptr(function);
    let known = bodies
        .iter()
        .find(|(body, _)| std::ptr::addr_eq(*body, address));
    if let Some((_, may_fail)) = known {
        return *may_fail;
    }
    let Some(body) = &function.resolved_body else {
        return false;
    };
    let roots: Vec<_> = body.nodes().collect();
    let may_fail = Liveness::walk(&roots, &mut |_, _| {}, bodies).may_fail;
    bodies.push((address, may_fail));
    may_fail
}

fn ids(columns: &[r::ResolvedColumn]) -> impl Iterator<Item = usize> {
    columns.iter().map(|column| column.id)
}
