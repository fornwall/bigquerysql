use super::{Analyzer, NamedColumn, Scope};
use crate::ascii::EqIgnoreCase as _;
use crate::ast;
use crate::catalog::PropertyGraph;
use crate::error::{Error, Result, Span};
use crate::resolved as r;
use std::sync::Arc;

pub(super) const GRAPH_TABLE_PRODUCER: &str = "$graph_table";

/// The graph query being resolved.
#[derive(Default)]
pub(super) struct GraphQuery {
    property_graph: Option<Arc<dyn PropertyGraph>>,
    /// How many anonymous pattern elements have been named `$element<n>`.
    anonymous_element_count: usize,
    /// The input columns an inline CALL subquery captures.
    call_captures: Vec<NamedColumn>,
}

pub(super) fn ambiguous_name(span: Span, name: &str) -> Error {
    Error::name_ambiguous(
        Some(span),
        format!(
            "Ambiguous name: {}",
            crate::lexer::keyword::to_identifier_literal(name)
        ),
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
            return Err(Error::name_ambiguous(
                Some(span),
                format!(
                    "Variable name: {} already exists",
                    crate::lexer::keyword::to_identifier_literal(name)
                ),
            ));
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

    pub(super) fn resolve_graph_table(
        &mut self,
        query: &ast::GraphTableQuery,
    ) -> Result<(r::Scan, Scope)> {
        let graph = self.graph_of_table_query(query)?;
        let (scan, names) =
            self.with_active_property_graph(graph.clone(), |analyzer| match &query.body {
                ast::GraphTableBody::Block(ops) => {
                    analyzer.resolve_graph_operator_block(graph, ops)
                }
                ast::GraphTableBody::Match { match_op, columns } => {
                    analyzer.resolve_graph_table_match(graph, match_op, columns.as_deref())
                }
            })?;
        let resolved = self.resolve_graph_table_postfix(
            &query.postfix,
            operator::WorkingTable {
                scan,
                names,
                names_span: query.span,
            },
        )?;
        Ok((resolved.scan, self.scope_of(resolved.names)))
    }

    fn graph_of_table_query(&self, query: &ast::GraphTableQuery) -> Result<Arc<dyn PropertyGraph>> {
        let graph = match &query.graph {
            Some(path) => Some(self.find_property_graph(path)?),
            None => self.graph.property_graph.clone(),
        };
        self.validate_graph_table_patterns(&query.body)?;
        match (&query.body, graph) {
            (ast::GraphTableBody::Block(ops), Some(_))
                if query.graph.is_none() && !starts_with_match(ops) =>
            {
                Err(Error::invalid_clause(
                    Some(ops.span),
                    "Match should be the first operator when the graph reference is omitted",
                ))
            }
            (_, Some(graph)) => Ok(graph),
            (ast::GraphTableBody::Block(_), None) => Err(Error::unsupported(
                "graph-less GQL subquery outside an active property graph",
            )),
            (ast::GraphTableBody::Match { .. }, None) => Err(Error::unsupported(
                "graph context inheritance for a direct GRAPH_TABLE match",
            )),
        }
    }

    fn find_property_graph(&self, path: &ast::PathExpression) -> Result<Arc<dyn PropertyGraph>> {
        let names = path.name_strs();
        self.property_graph_named(&names, Some(path.span))
    }

    pub(super) fn property_graph_named(
        &self,
        names: &[&str],
        span: Option<Span>,
    ) -> Result<Arc<dyn PropertyGraph>> {
        let found = super::catalog_hit(self.catalog.find_property_graph(names), span)
            .map_err(|error| error.with_object_path(names.iter().copied()))?;
        found.ok_or_else(|| {
            Error::property_graph_not_found(
                None,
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

#[cfg(test)]
mod tests {
    use super::super::analyze;
    use crate::catalog::{SimpleCatalog, SimplePropertyGraph};
    use crate::dialect::ErrorExt as _;
    use crate::error::Error;
    use crate::options::AnalyzeOptions;

    fn graph_catalog() -> SimpleCatalog {
        SimpleCatalog::new().with_property_graph(SimplePropertyGraph::new(["g"]))
    }

    fn analyze_with(sql: &str) -> Error {
        let stmt = crate::parser::parse(sql).expect("graph syntax parses");
        analyze(&stmt, sql, &graph_catalog(), &AnalyzeOptions::default())
            .expect_err("graph INSERT is unsupported")
    }

    #[test]
    fn graph_insert_is_rejected_where_upstream_gates_it() {
        let insert = analyze_with("GRAPH g INSERT (n:Person {id: 1})");
        assert_eq!(
            insert.upstream_string(),
            "ERROR: Graph INSERT is not supported [at 1:9]"
        );
    }

    #[test]
    fn an_insert_inside_a_call_subquery_is_rejected_in_its_turn() {
        let insert =
            analyze_with("GRAPH g MATCH (a) CALL (a) { INSERT (n:Person {id: 1}) } RETURN 1 AS x");
        assert_eq!(
            insert.upstream_string(),
            "ERROR: Graph INSERT is not supported [at 1:30]",
        );
    }
}
