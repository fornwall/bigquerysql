use super::{Analyzer, NamedColumn};
use crate::ast;
use crate::error::{AnalysisKind, Error, Result, Span};
use crate::resolved as r;

pub(super) const GRAPH_TABLE_PRODUCER: &str = "$graph_table";

/// The graph query being resolved.
#[derive(Default)]
pub(super) struct GraphQuery {
    property_graph: Option<std::sync::Arc<dyn crate::catalog::PropertyGraph>>,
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

fn declared_property(
    graph: &dyn crate::catalog::PropertyGraph,
    name: &str,
    span: Span,
) -> Result<std::sync::Arc<crate::catalog::InstalledGraphPropertyDeclaration>> {
    graph.find_property_declaration(name).ok_or_else(|| {
        Error::catalog_failure(
            Some(span),
            format!("No declaration found for property '{name}'."),
        )
    })
}

pub(super) fn is_int64_literal_or_parameter(expr: &r::Expr) -> bool {
    matches!(
        expr,
        r::Expr::Literal {
            ty: crate::types::Type::Int64,
            ..
        } | r::Expr::Parameter {
            ty: crate::types::Type::Int64,
            ..
        }
    )
}

mod functions;

pub(super) use functions::property_exists_arity;
mod operator;
mod pattern;
mod shaping;
mod subquery;
mod tail;
mod tvf;

impl Analyzer<'_> {
    fn reject_graph_capture_redeclaration(&self, name: &str, span: Span) -> Result<()> {
        if self
            .graph
            .call_captures
            .iter()
            .any(|captured| captured.name.eq_ignore_ascii_case(name))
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

    pub(super) fn resolve_graph_table_frontier(
        &mut self,
        query: &ast::GraphTableQuery,
    ) -> Result<(r::Scan, Vec<NamedColumn>)> {
        let property_graph = self.prepare_graph_table(query)?;
        if query.postfix.is_empty() {
            self.resolve_graph_table_body(query, property_graph)
        } else {
            self.resolve_graph_table_body_with_postfix(query, property_graph)
        }
    }

    fn resolve_graph_table_body(
        &mut self,
        query: &ast::GraphTableQuery,
        property_graph: std::sync::Arc<dyn crate::catalog::PropertyGraph>,
    ) -> Result<(r::Scan, Vec<NamedColumn>)> {
        self.with_active_property_graph(property_graph.clone(), |analyzer| match &query.body {
            ast::GraphTableBody::Block(ops) => {
                analyzer.resolve_graph_operator_block(property_graph, ops)
            }
            ast::GraphTableBody::Match { match_op, shape } => {
                analyzer.resolve_graph_table_match(property_graph, match_op, shape.as_deref())
            }
        })
    }

    fn resolve_graph_table_body_with_postfix(
        &mut self,
        query: &ast::GraphTableQuery,
        property_graph: std::sync::Arc<dyn crate::catalog::PropertyGraph>,
    ) -> Result<(r::Scan, Vec<NamedColumn>)> {
        let (scan, names) = self.resolve_graph_table_body(query, property_graph)?;
        let resolved = self.resolve_graph_table_postfix(
            &query.postfix,
            operator::WorkingTable {
                scan,
                names,
                names_span: query.span,
            },
        )?;
        Ok((resolved.scan, resolved.names))
    }

    fn prepare_graph_table(
        &self,
        query: &ast::GraphTableQuery,
    ) -> Result<std::sync::Arc<dyn crate::catalog::PropertyGraph>> {
        let explicit_graph = query
            .graph
            .as_ref()
            .map(|graph| self.find_property_graph(graph))
            .transpose()?;
        let property_graph = explicit_graph.or_else(|| self.graph.property_graph.clone());

        if let ast::GraphTableBody::Block(ops) = &query.body {
            refuse_graph_insert(ops)?;
        }
        self.validate_graph_table_body_frontier(&query.body)?;

        match (&query.body, property_graph) {
            (ast::GraphTableBody::Block(ops), Some(property_graph)) => {
                if query.graph.is_none() && !starts_with_match(ops) {
                    return Err(Error::invalid_clause(
                        Some(ops.span),
                        "Match should be the first operator when the graph reference is omitted",
                    ));
                }
                Ok(property_graph)
            }
            (ast::GraphTableBody::Block(_), None) => Err(Error::unsupported(
                "graph-less GQL subquery outside an active property graph",
            )),
            (ast::GraphTableBody::Match { .. }, Some(property_graph)) => Ok(property_graph),
            (ast::GraphTableBody::Match { .. }, None) => Err(Error::unsupported(
                "graph context inheritance for a direct GRAPH_TABLE match",
            )),
        }
    }

    fn find_property_graph(
        &self,
        path: &ast::PathExpression,
    ) -> Result<std::sync::Arc<dyn crate::catalog::PropertyGraph>> {
        let names = super::name_strs(path);
        self.property_graph_named(&names, Some(path.span))
    }

    pub(super) fn property_graph_named(
        &self,
        names: &[&str],
        span: Option<crate::error::Span>,
    ) -> Result<std::sync::Arc<dyn crate::catalog::PropertyGraph>> {
        let found = super::catalog_hit(self.catalog.find_property_graph(names), span)
            .map_err(|error| error.naming_the_unresolved_object_path(names))?;
        found.ok_or_else(|| {
            Error::property_graph_not_found(
                None,
                format!("Not found: Property graph {}", names.join(".")),
            )
            .naming_the_unresolved_object_path(names)
        })
    }
}

fn refuse_graph_insert(ops: &ast::GqlOperatorList) -> Result<()> {
    if let Some(insert) = first_insert(ops) {
        return Err(Error::analysis_of(
            AnalysisKind::FeatureNotEnabled,
            Some(insert.span),
            "Graph INSERT is not supported",
        ));
    }
    Ok(())
}

fn starts_with_match(ops: &ast::GqlOperatorList) -> bool {
    match ops.ops.first() {
        Some(ast::GqlOperator::Match(_)) => true,
        Some(ast::GqlOperator::List(nested)) => starts_with_match(nested),
        Some(ast::GqlOperator::SetOperation(set)) => {
            set.inputs.first().is_some_and(starts_with_match)
        }
        _ => false,
    }
}

fn first_insert(ops: &ast::GqlOperatorList) -> Option<&ast::GqlInsert> {
    for op in &ops.ops {
        match op {
            ast::GqlOperator::Insert(insert) => return Some(insert),
            ast::GqlOperator::List(nested) => {
                if let Some(insert) = first_insert(nested) {
                    return Some(insert);
                }
            }
            ast::GqlOperator::SetOperation(set) => {
                for input in &set.inputs {
                    if let Some(insert) = first_insert(input) {
                        return Some(insert);
                    }
                }
            }
            _ => {}
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::super::analyze;
    use crate::catalog::{SimpleCatalog, SimplePropertyGraph};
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
    fn graph_insert_is_refused_where_upstream_gates_it() {
        let insert = analyze_with("GRAPH g INSERT (n:Person {id: 1})");
        assert_eq!(
            insert.upstream_string(),
            "ERROR: Graph INSERT is not supported [at 1:9]"
        );
    }

    #[test]
    fn an_insert_inside_a_call_subquery_is_refused_by_the_operator_dispatch_instead() {
        let insert =
            analyze_with("GRAPH g MATCH (a) CALL (a) { INSERT (n:Person {id: 1}) } RETURN 1 AS x");
        assert_eq!(
            insert.upstream_string(),
            "ERROR: Graph INSERT is not supported [at 1:30]",
            "`refuse_graph_insert` does not descend into an inline CALL subquery, so the \
             INSERT arm of `resolve_graph_operator_list` is the only site this reaches and it \
             owes the same sentence, span and feature citation as the walk",
        );
    }
}
