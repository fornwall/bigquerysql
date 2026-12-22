use super::*;
use crate::analyzer::{ColumnIdSet, referenced_column_ids};
use crate::resolved::visit::Node;
use std::collections::{HashMap, HashSet};

/// Where an expression is computed.
pub(super) struct Location<'a> {
    with_entry: Option<&'a str>,
    /// The computed columns it is part of.
    columns: Vec<usize>,
    analytic_is_local: bool,
}

impl<'a> Location<'a> {
    pub(super) fn of(ancestors: &[Node<'a>]) -> Self {
        let columns = ancestors.iter().enumerate().filter_map(|(at, node)| {
            let Node::ComputedColumn(r::ComputedColumn { column, .. }) = node else {
                return None;
            };
            (!is_the_value_of_a_subquery(&ancestors[..at], column.id)).then_some(column.id)
        });
        Location {
            with_entry: enclosing_with_entry(ancestors),
            columns: columns.collect(),
            analytic_is_local: ancestors.iter().all(|node| match node {
                Node::WithEntry(_) | Node::Expr(r::Expr::SubqueryExpr(_)) => false,
                Node::Scan(scan) => matches!(
                    scan,
                    r::Scan::Project(_)
                        | r::Scan::Filter(_)
                        | r::Scan::OrderBy(_)
                        | r::Scan::LimitOffset(_)
                        | r::Scan::Analytic(_)
                ),
                _ => true,
            }),
        }
    }

    pub(super) fn is_in_a_with_entry(&self) -> bool {
        self.with_entry.is_some()
    }
}

/// Whether the innermost of `ancestors` that is an expression is a subquery whose value is `column`,
/// which is read where the subquery is.
fn is_the_value_of_a_subquery(ancestors: &[Node<'_>], column: usize) -> bool {
    let expr = ancestors.iter().rev().find_map(|node| node.as_expr());
    matches!(expr, Some(r::Expr::SubqueryExpr(subquery))
        if subquery.subquery_type != r::SubqueryType::Exists
            && ids(subquery.subquery.column_list()).any(|output| output == column))
}

fn enclosing_with_entry<'a>(ancestors: &[Node<'a>]) -> Option<&'a str> {
    ancestors.iter().rev().find_map(|node| match node {
        Node::WithEntry(entry) => Some(entry.name.as_str()),
        _ => None,
    })
}

/// What the result of a statement reads, as far as that is known.
pub(super) struct Liveness<'a> {
    live_entries: HashSet<&'a str>,
    /// The columns read if the query they are in is.
    read: ColumnIdSet,
    maybe_read: ColumnIdSet,
    has_untracked_scan: bool,
    has_analytic_scan: bool,
}

impl<'a> Liveness<'a> {
    /// Calls `on_exit` for each node of `stmt` after its children, with its ancestors.
    pub(super) fn of(
        stmt: &'a r::Statement,
        mut on_exit: impl FnMut(Node<'a>, &[Node<'a>]),
    ) -> Self {
        let mut read = ColumnIdSet::default();
        referenced_column_ids(Node::Statement(stmt), &mut read);
        let mut live = Liveness {
            live_entries: HashSet::new(),
            maybe_read: read.clone(),
            read,
            has_untracked_scan: false,
            has_analytic_scan: false,
        };
        let mut entries = HashMap::new();
        // Each `WITH` entry read, with the entry that reads it.
        let mut references = Vec::new();
        // Each column that copies another, with that one.
        let mut copies = Vec::new();
        let mut stack = vec![(Node::Statement(stmt), false)];
        let mut ancestors = Vec::new();
        let mut children = Vec::new();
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
                    entries.insert(entry.name.as_str(), entry.subquery.column_list());
                }
                Node::Expr(r::Expr::SubqueryExpr(subquery))
                    if subquery.subquery_type != r::SubqueryType::Exists =>
                {
                    live.maybe_read.extend(ids(subquery.subquery.column_list()));
                }
                Node::Scan(r::Scan::WithRef(reference)) => {
                    let name = reference.with_query_name.as_str();
                    references.push((name, enclosing_with_entry(&ancestors)));
                    copies.extend(ids(&reference.column_list).zip(ids(entries[name])));
                }
                Node::Scan(r::Scan::SetOperation(set)) => {
                    for input in &set.input_item_list {
                        let inputs = &input.output_column_list;
                        live.maybe_read.extend(ids(inputs));
                        if set.column_match_mode == r::SetOperationColumnMatchMode::ByPosition {
                            copies.extend(ids(&set.column_list).zip(ids(inputs)));
                        }
                    }
                }
                Node::Scan(r::Scan::Analytic(_)) => live.has_analytic_scan = true,
                Node::Scan(scan) => {
                    live.has_untracked_scan |= !matches!(
                        scan,
                        r::Scan::SingleRow
                            | r::Scan::Table(_)
                            | r::Scan::Project(_)
                            | r::Scan::Filter(_)
                            | r::Scan::OrderBy(_)
                            | r::Scan::LimitOffset(_)
                            | r::Scan::Join(_)
                            | r::Scan::Array(_)
                            | r::Scan::With(_)
                    );
                }
                _ => {}
            }
        }
        // A tree holds what is read before what reads it.
        for (name, reader) in references.into_iter().rev() {
            if reader.is_none_or(|reader| live.live_entries.contains(reader)) {
                live.live_entries.insert(name);
            }
        }
        for (copy, column) in copies.into_iter().rev() {
            for columns in [&mut live.read, &mut live.maybe_read] {
                if columns.contains(copy) {
                    columns.insert(column);
                }
            }
        }
        live
    }

    fn reads_the_query_of(&self, location: &Location<'_>) -> bool {
        (location.with_entry).is_none_or(|entry| self.live_entries.contains(entry))
    }

    pub(super) fn surely_ignores(&self, location: &Location<'_>) -> bool {
        let mut columns = location.columns.iter();
        !self.reads_the_query_of(location)
            || !self.has_untracked_scan
                && (!self.has_analytic_scan || location.analytic_is_local)
                && columns.any(|id| !self.maybe_read.contains(*id))
    }

    pub(super) fn surely_reads(&self, location: &Location<'_>) -> bool {
        let mut columns = location.columns.iter();
        self.reads_the_query_of(location) && columns.all(|id| self.read.contains(*id))
    }
}

fn ids(columns: &[r::ResolvedColumn]) -> impl Iterator<Item = usize> {
    columns.iter().map(|column| column.id)
}
