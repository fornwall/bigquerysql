//! What the result of a statement reads. BigQuery drops the rest before it checks some rules.

use super::walk::entry_read;
use super::*;
use crate::analyzer::{ColumnIdSet, referenced_column_ids};
use crate::resolved::visit::Node;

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
                | r::Scan::Aggregate(_)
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
}

impl<'a> Liveness<'a> {
    /// Calls `on_exit` for each node of `stmt` after its children, with its ancestors.
    pub(super) fn of(
        stmt: &'a r::Statement,
        on_exit: &mut dyn FnMut(Node<'a>, &[Node<'a>]),
    ) -> Self {
        let mut read = ColumnIdSet::default();
        referenced_column_ids(Node::Statement(stmt), &mut read);
        let mut entries = Vec::new();
        let mut row_counts = RowCounts::default();
        // Each `WITH` entry read, with the entry that reads it.
        let mut references = Vec::new();
        // Each column that copies another, with that one.
        let mut copies = Vec::new();
        let mut stack = vec![(Node::Statement(stmt), false)];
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
                    // BigQuery computes a column that nothing reads if that may fail because a
                    // subquery returns several rows (dry runs of 2026-12-29).
                    if subquery.subquery_type == r::SubqueryType::Scalar
                        && !row_counts.may_be_one(query)
                    {
                        let is_a_subquery =
                            |node: &Node<'_>| matches!(node, Node::Expr(r::Expr::SubqueryExpr(_)));
                        let block = ancestors.iter().rposition(is_a_subquery).unwrap_or(0);
                        read.extend(computed_columns(&ancestors[block..]));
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
        Liveness { live_entries, read }
    }

    pub(super) fn reads(&self, location: &Location<'_>) -> bool {
        (location.with_entry).is_none_or(|entry| self.live_entries.contains(&entry))
            && location.columns.iter().all(|id| self.read.contains(*id))
    }
}

fn ids(columns: &[r::ResolvedColumn]) -> impl Iterator<Item = usize> {
    columns.iter().map(|column| column.id)
}
