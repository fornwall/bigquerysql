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
    fn function_called_by(self, expr: &r::Expr) -> Option<&Arc<dyn UserDefinedFunction>> {
        match self {
            Following::NoCall => None,
            Following::EveryCall => expr.user_defined_function(),
        }
    }
}

pub(super) struct Nodes<'a> {
    visits: Vec<Visit<'a>>,
}

impl<'a> Nodes<'a> {
    pub(super) fn of(stmt: &'a r::Statement, following: Following) -> Self {
        let mut nodes = Nodes { visits: Vec::new() };
        let mut stack = vec![Visit {
            node: r::visit::Node::Statement(stmt),
            place: Place::OutsideAGraphTable,
        }];
        let mut children = Vec::new();
        let mut followed = HashSet::new();
        while let Some(visit) = stack.pop() {
            nodes.visits.push(visit);
            push_children_a_rule_reads(visit.node, &mut children);
            stack.extend(children.drain(..).rev().map(|node| visit.child(node)));
            if let Some(expr) = visit.node.as_expr()
                && let Some(function) = following.function_called_by(expr)
                && followed.insert(Arc::as_ptr(function))
                && let Some(body) = function.resolved_body()
            {
                stack.push(Visit::called_body(r::visit::Node::Expr(body.expr)));
                stack.extend(
                    body.aggregate_expression_list
                        .iter()
                        .rev()
                        .map(|column| Visit::called_body(r::visit::Node::ComputedColumn(column))),
                );
            }
        }
        nodes
    }

    pub(super) fn in_the_statement(&self) -> impl Iterator<Item = r::visit::Node<'a>> + '_ {
        self.visits
            .iter()
            .filter(|visit| visit.place != Place::InACalledBody)
            .map(|visit| visit.node)
    }

    pub(super) fn outside_a_graph_table(&self) -> impl Iterator<Item = r::visit::Node<'a>> + '_ {
        self.visits
            .iter()
            .filter(|visit| visit.place == Place::OutsideAGraphTable)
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

pub(super) fn push_children_a_rule_reads<'a>(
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

pub(super) fn nodes_a_rule_reads(
    root: r::visit::Node<'_>,
) -> impl Iterator<Item = r::visit::Node<'_>> {
    let mut stack = vec![root];
    std::iter::from_fn(move || {
        let node = stack.pop()?;
        let from = stack.len();
        push_children_a_rule_reads(node, &mut stack);
        stack[from..].reverse();
        Some(node)
    })
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Place {
    OutsideAGraphTable,
    InAGraphTable,
    InACalledBody,
}

#[derive(Clone, Copy)]
struct Visit<'a> {
    node: r::visit::Node<'a>,
    place: Place,
}

impl<'a> Visit<'a> {
    fn child(self, node: r::visit::Node<'a>) -> Visit<'a> {
        let place = if self.place == Place::OutsideAGraphTable
            && matches!(node.as_scan(), Some(r::Scan::GraphTable(_)))
        {
            Place::InAGraphTable
        } else {
            self.place
        };
        Visit { node, place }
    }

    fn called_body(node: r::visit::Node<'a>) -> Visit<'a> {
        Visit {
            node,
            place: Place::InACalledBody,
        }
    }
}
