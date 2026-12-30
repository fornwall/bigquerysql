use super::{Analyzer, NamedColumn, Scope};
use crate::ascii::AsciiCase as _;
use crate::ast;
use crate::catalog::PropertyGraph;
use crate::error::{AnalysisKind, Error, Result, Span};
use crate::resolved as r;
use crate::types::GraphElementType;
use operator::WorkingTable;
use std::sync::Arc;

pub(super) const GRAPH_TABLE_PRODUCER: &str = "$graph_table";

/// The graph query being resolved.
#[derive(Default)]
pub(super) struct GraphQuery {
    property_graph: Option<Arc<PropertyGraph>>,
    /// How many anonymous pattern elements have been named `$element<n>`.
    anonymous_element_count: usize,
    /// The input columns an inline CALL subquery captures.
    call_captures: Vec<NamedColumn>,
}

pub(super) fn ambiguous_name(span: Span, name: &str) -> Error {
    invalid!(
        span,
        "Ambiguous name: {}",
        crate::lexer::keyword::to_identifier_literal(name)
    )
}

mod functions;
mod operator;
mod order_page;
mod pattern;
mod subquery;
mod table_match;
mod tvf;

pub(super) use functions::{property_exists_arity, result_type};

impl Analyzer<'_> {
    fn reject_graph_capture_redeclaration(&self, name: &str, span: Span) -> Result<()> {
        if self
            .graph
            .call_captures
            .iter()
            .any(|captured| captured.name.eq_ignore_case(name))
        {
            reject!(
                span,
                "Variable name: {} already exists",
                crate::lexer::keyword::to_identifier_literal(name)
            );
        }
        Ok(())
    }

    fn reject_graph_output_capture_collisions(
        &self,
        names: &[NamedColumn],
        span: Span,
    ) -> Result<()> {
        for named in names {
            self.reject_graph_capture_redeclaration(&named.name, span)?;
        }
        Ok(())
    }

    /// Resolves a query of the graph that `explicit` names, or else of the graph around it.
    fn in_graph<T>(
        &mut self,
        explicit: Option<&ast::PathExpression>,
        span: Span,
        resolve: impl FnOnce(&mut Self) -> Result<T>,
    ) -> Result<T> {
        let graph = match (explicit, &self.graph.property_graph) {
            (Some(path), _) => self.property_graph_named(&path.name_strs(), Some(path.span))?,
            (None, Some(graph)) => Arc::clone(graph),
            (None, None) => reject!(
                span,
                "No graph reference found in the current context of graph subquery. Try starting \
                 the graph subquery with the GRAPH clause"
            ),
        };
        let query = GraphQuery {
            property_graph: Some(graph),
            ..GraphQuery::default()
        };
        let outer = std::mem::replace(&mut self.graph, query);
        let result = resolve(self);
        self.graph = outer;
        result
    }

    /// The graph whose query is being resolved.
    fn property_graph(&self) -> Arc<PropertyGraph> {
        let graph = self.graph.property_graph.as_ref();
        Arc::clone(graph.expect("a graph query is being resolved"))
    }

    pub(super) fn resolve_graph_table(
        &mut self,
        query: &ast::GraphTableQuery,
    ) -> Result<(r::Scan, Scope)> {
        let (scan, names) = self.in_graph(query.graph.as_ref(), query.span, |analyzer| {
            let ops = match &query.body {
                ast::GraphTableBody::Match { match_op, columns } => {
                    return analyzer.resolve_graph_table_match(match_op, columns.as_deref());
                }
                ast::GraphTableBody::Block(ops) => ops,
            };
            if query.graph.is_none() && !starts_with_match(ops) {
                reject!(
                    ops.span,
                    "Match should be the first operator when the graph reference is omitted"
                );
            }
            let input = WorkingTable::single_row(ops.span);
            let resolved = analyzer.resolve_graph_operator_list(ops, input)?;
            Ok((analyzer.graph_table_scan(resolved.scan), resolved.names))
        })?;
        Ok((scan, self.scope_of(names)))
    }

    fn graph_table_scan(&self, input: r::Scan) -> r::Scan {
        r::Scan::GraphTable(r::GraphTableScan {
            property_graph: self.property_graph(),
            column_list: input.column_list().to_vec(),
            input_scan: Box::new(input),
            shape_expr_list: Vec::new(),
        })
    }

    /// The graph that `element` belongs to.
    fn property_graph_of(
        &self,
        element: &GraphElementType,
        span: Option<Span>,
    ) -> Result<Arc<PropertyGraph>> {
        let names: Vec<&str> = element.graph_reference.iter().map(String::as_str).collect();
        self.property_graph_named(&names, span)
    }

    pub(super) fn property_graph_named(
        &self,
        names: &[&str],
        span: Option<Span>,
    ) -> Result<Arc<PropertyGraph>> {
        let found = super::catalog_hit(self.catalog.find_property_graph(names), span)
            .map_err(|error| error.with_object_path(names.iter().copied()))?;
        found.ok_or_else(|| {
            Error::analysis(
                AnalysisKind::PropertyGraphNotFound,
                format!("Not found: Property graph {}", names.join(".")),
            )
            .with_object_path(names.iter().copied())
        })
    }
}

fn starts_with_match(ops: &ast::GqlOperatorList) -> bool {
    match ops.first() {
        Some(ast::GqlOperator::Match(_)) => true,
        Some(ast::GqlOperator::List(nested)) => starts_with_match(nested),
        Some(ast::GqlOperator::SetOperation(set)) => {
            set.inputs.first().is_some_and(starts_with_match)
        }
        _ => false,
    }
}
