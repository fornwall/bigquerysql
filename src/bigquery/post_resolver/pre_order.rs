use super::*;
use crate::function::UserDefinedFunction;
use std::collections::HashSet;
use std::sync::Arc;

#[derive(Clone, Copy)]
pub(super) enum Following {
    NoCall,
    EveryCall,
}

impl Following {
    /// The body of the user-defined function `expr` calls, the first time a walk reaches a call
    /// to it: the aggregates an aggregate function computes, then the body expression.
    pub(super) fn body_called_by<'a>(
        self,
        expr: &'a r::Expr,
        followed: &mut Followed,
    ) -> Option<impl DoubleEndedIterator<Item = r::visit::Node<'a>>> {
        let function = match self {
            Following::NoCall => None,
            Following::EveryCall => expr.user_defined_function(),
        }?;
        if !followed.insert(Arc::as_ptr(function)) {
            return None;
        }
        let body = function.resolved_body()?;
        Some(
            body.aggregate_expression_list
                .iter()
                .map(r::visit::Node::ComputedColumn)
                .chain(std::iter::once(r::visit::Node::Expr(body.expr))),
        )
    }
}

/// The functions a walk has followed into, each read once.
pub(super) type Followed = HashSet<*const dyn UserDefinedFunction>;

/// A walk's emptied working buffers, which the next walk reuses instead of allocating its own.
#[derive(Default)]
pub(super) struct Buffers<'a> {
    pub(super) children: Vec<r::visit::Node<'a>>,
    pub(super) followed: Followed,
}

pub(super) struct Nodes<'a> {
    visits: Vec<Visit<'a>>,
    spare: Buffers<'a>,
}

impl<'a> Nodes<'a> {
    pub(super) fn of(stmt: &'a r::Statement, following: Following) -> Self {
        let mut visits = Vec::new();
        let mut stack = vec![Visit::statement(stmt)];
        let mut spare = Buffers::default();
        while let Some(visit) = stack.pop() {
            visits.push(visit);
            push_children_except_options(visit.node, &mut spare.children);
            stack.extend(spare.children.drain(..).rev().map(|node| visit.child(node)));
            if let Some(expr) = visit.node.as_expr()
                && let Some(body) = following.body_called_by(expr, &mut spare.followed)
            {
                stack.extend(body.rev().map(Visit::called_body));
            }
        }
        spare.followed.clear();
        Nodes { visits, spare }
    }

    /// The buffers that listed these nodes, for another walk of the same statement.
    pub(super) fn take_buffers(&mut self) -> Buffers<'a> {
        std::mem::take(&mut self.spare)
    }

    pub(super) fn in_the_statement(&self) -> impl Iterator<Item = r::visit::Node<'a>> + '_ {
        self.visits
            .iter()
            .filter(|visit| visit.place != Place::InACalledBody)
            .map(|visit| visit.node)
    }

    pub(super) fn through_called_bodies(
        &self,
    ) -> impl Iterator<Item = (r::visit::Node<'a>, bool)> + '_ {
        self.visits
            .iter()
            .map(|visit| (visit.node, visit.place == Place::InACalledBody))
    }
}

pub(super) fn push_children_except_options<'a>(
    node: r::visit::Node<'a>,
    out: &mut Vec<r::visit::Node<'a>>,
) {
    let from = out.len();
    node.children(out);
    out.extract_if(from.., |node| {
        matches!(node, r::visit::Node::ResolvedOption(_))
    })
    .for_each(drop);
}

pub(super) fn nodes_except_options(
    root: r::visit::Node<'_>,
) -> impl Iterator<Item = r::visit::Node<'_>> {
    let mut stack = vec![root];
    std::iter::from_fn(move || {
        let node = stack.pop()?;
        let from = stack.len();
        push_children_except_options(node, &mut stack);
        stack[from..].reverse();
        Some(node)
    })
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Place {
    OutsideAGraphTable,
    InAGraphTable,
    InACalledBody,
}

#[derive(Clone, Copy)]
pub(super) struct Visit<'a> {
    pub(super) node: r::visit::Node<'a>,
    pub(super) place: Place,
}

impl<'a> Visit<'a> {
    pub(super) fn statement(stmt: &'a r::Statement) -> Visit<'a> {
        Visit {
            node: r::visit::Node::Statement(stmt),
            place: Place::OutsideAGraphTable,
        }
    }

    pub(super) fn child(self, node: r::visit::Node<'a>) -> Visit<'a> {
        let place = if self.place == Place::OutsideAGraphTable
            && matches!(node.as_scan(), Some(r::Scan::GraphTable(_)))
        {
            Place::InAGraphTable
        } else {
            self.place
        };
        Visit { node, place }
    }

    pub(super) fn called_body(node: r::visit::Node<'a>) -> Visit<'a> {
        Visit {
            node,
            place: Place::InACalledBody,
        }
    }
}
