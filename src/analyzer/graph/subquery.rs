use std::rc::Rc;
use std::sync::Arc;

use crate::ast;
use crate::catalog::PropertyGraph;
use crate::error::{Error, Result};
use crate::resolved as r;
use crate::types::Type;

use super::super::scope::{CorrelationScope, Lookup};
use super::super::{Analyzer, NameList, NamedColumn, Scope};
use super::operator::{WorkingTable, check_unambiguous};
use super::{GRAPH_TABLE_PRODUCER, ambiguous_name, refuse_a_graph_insert};

impl Analyzer<'_> {
    pub(super) fn with_active_property_graph<T>(
        &mut self,
        graph: Arc<dyn PropertyGraph>,
        resolve: impl FnOnce(&mut Self) -> Result<T>,
    ) -> Result<T> {
        let outer = self.active_property_graph.replace(graph);
        let outer_element_count = std::mem::take(&mut self.graph_anonymous_element_count);
        let outer_captures = std::mem::take(&mut self.graph_call_captures);
        let result = resolve(self);
        self.active_property_graph = outer;
        self.graph_anonymous_element_count = outer_element_count;
        self.graph_call_captures = outer_captures;
        result
    }

    fn graph_for_subquery(
        &self,
        explicit: Option<&ast::PathExpression>,
    ) -> Result<Arc<dyn PropertyGraph>> {
        if let Some(path) = explicit {
            return self.find_property_graph(path);
        }
        self.active_property_graph.clone().ok_or_else(|| {
            Error::unsupported("graph-less GQL subquery outside an active property graph")
        })
    }

    pub(in crate::analyzer) fn resolve_graph_pattern_exists_subquery(
        &mut self,
        query: &ast::GqlGraphPatternQuery,
    ) -> Result<(r::Scan, Vec<NamedColumn>)> {
        let graph = self.graph_for_subquery(query.graph.as_ref())?;
        self.with_active_property_graph(graph.clone(), |analyzer| {
            let (mut pattern, _) =
                analyzer.resolve_graph_pattern(graph.as_ref(), &query.pattern, &[])?;
            let pattern_columns = pattern.column_list().to_vec();
            let r::Scan::GraphPattern(pattern_scan) = &mut pattern else {
                unreachable!("graph pattern resolver returns GraphPatternScan")
            };
            pattern_scan.input_scan = Some(Box::new(r::Scan::SingleRow));

            Ok(analyzer.finish_exists_graph_scan(graph, pattern, pattern_columns))
        })
    }

    pub(in crate::analyzer) fn resolve_graph_linear_exists_subquery(
        &mut self,
        query: &ast::GqlLinearOpsQuery,
    ) -> Result<(r::Scan, Vec<NamedColumn>)> {
        refuse_a_graph_insert(&query.ops)?;
        let graph = self.graph_for_subquery(query.graph.as_ref())?;
        self.with_active_property_graph(graph.clone(), |analyzer| {
            let resolved = analyzer.resolve_graph_operator_list(
                graph.as_ref(),
                &query.ops,
                WorkingTable {
                    scan: r::Scan::SingleRow,
                    names: Vec::new(),
                    names_span: query.span,
                },
            )?;
            let input_columns = resolved.scan.column_list().to_vec();
            Ok(analyzer.finish_exists_graph_scan(graph, resolved.scan, input_columns))
        })
    }

    fn finish_exists_graph_scan(
        &mut self,
        graph: Arc<dyn PropertyGraph>,
        input: r::Scan,
        input_columns: Vec<r::ResolvedColumn>,
    ) -> (r::Scan, Vec<NamedColumn>) {
        let name: Arc<str> = "literal_true".into();
        let column = self.new_column(GRAPH_TABLE_PRODUCER, Arc::clone(&name), Type::Bool);
        self.recorded_column_access.insert(column.id);

        let project = crate::analyzer::project_scan(
            r::Scan::GraphRef(r::GraphRefScan {
                column_list: input_columns,
            }),
            vec![r::ComputedColumn {
                column: column.clone(),
                expr: super::super::types::lit(r::Value::Bool(true), Type::Bool),
            }],
            vec![column.clone()],
        );
        let inner = match input {
            r::Scan::GraphLinear(mut linear) => {
                linear.scan_list.push(project);
                linear.column_list = vec![column.clone()];
                r::Scan::GraphLinear(linear)
            }
            input => r::Scan::GraphLinear(r::GraphLinearScan {
                scan_list: vec![input, project],
                column_list: vec![column.clone()],
            }),
        };
        let linear = r::Scan::GraphLinear(r::GraphLinearScan {
            scan_list: vec![inner],
            column_list: vec![column.clone()],
        });
        let scan = r::Scan::GraphTable(r::GraphTableScan {
            property_graph: graph,
            input_scan: Box::new(linear),
            shape_expr_list: Vec::new(),
            column_list: vec![column.clone()],
        });
        (scan, vec![NamedColumn::implicit(name, column)])
    }

    pub(super) fn resolve_graph_inline_call(
        &mut self,
        call: &ast::GqlInlineSubqueryCall,
        input: WorkingTable,
    ) -> Result<WorkingTable> {
        let ast::QueryBody::Gql(gql) = &call.subquery.body else {
            return Err(Error::unsupported(
                "inline graph CALL body that is not a braced GQL query",
            ));
        };
        let query = &gql.graph_table;
        if let Some(graph) = &query.graph {
            return Err(Error::invalid_clause(
                Some(graph.span),
                "CALL subquery cannot specify a graph reference",
            ));
        }
        if call.partitioning {
            return Err(Error::invalid_clause(
                Some(query.span),
                "CALL PER on a subquery is not supported",
            ));
        }
        let Some(capture_list) = &call.names else {
            return Err(Error::invalid_clause(
                Some(call.subquery.span),
                "CALL with a subquery requires a name capture list",
            ));
        };
        let ast::GraphTableBody::Block(ops) = &query.body else {
            return Err(Error::unsupported(
                "inline graph CALL body that is not an operator block",
            ));
        };
        if call.optional && input.scan.column_list().is_empty() {
            return Err(Error::invalid_clause(
                Some(call.span),
                "OPTIONAL CALL is not supported on an input with no columns defined",
            ));
        }
        let graph = self.active_property_graph.clone().ok_or_else(|| {
            Error::unsupported("inline graph CALL outside an active property graph")
        })?;

        let mut captures = Vec::with_capacity(capture_list.names.len());
        let mut parameters = Vec::with_capacity(capture_list.names.len());
        for name in &capture_list.names {
            let local: Vec<&NamedColumn> = input
                .names
                .iter()
                .filter(|column| column.name.eq_ignore_ascii_case(&name.name))
                .collect();
            let (column, name_came_from_the_query_text, is_correlated) = match &local[..] {
                [only] => (&only.column, only.name_came_from_the_query_text, false),
                [_, ..] => return Err(ambiguous_name(name.span, &name.name)),
                [] => match self
                    .correlation
                    .as_deref()
                    .map_or(Lookup::NotFound, |scope| {
                        scope.lookup_unqualified(&name.name)
                    }) {
                    Lookup::ExplicitColumn(column) => (column, true, true),
                    Lookup::ImplicitColumn(column) => (column, false, true),
                    Lookup::Ambiguous => return Err(ambiguous_name(name.span, &name.name)),
                    Lookup::AccessError(message) => {
                        return Err(Error::invalid_clause(Some(name.span), message));
                    }
                    Lookup::FieldOf(_) | Lookup::NotFound => {
                        return Err(Error::name_not_found(
                            Some(name.span),
                            format!(
                                "Unrecognized name: {}",
                                crate::lexer::keyword::to_identifier_literal(&name.name)
                            ),
                        ));
                    }
                },
            };
            captures.push(if name_came_from_the_query_text {
                NamedColumn::explicit(name.name.as_str(), column.clone())
            } else {
                NamedColumn::implicit(name.name.as_str(), column.clone())
            });
            parameters.push(r::KeyColumnRef {
                column: column.clone(),
                is_correlated,
            });
        }
        parameters.sort_by_key(|parameter| parameter.column.id);
        parameters.dedup_by_key(|parameter| parameter.column.id);

        let capture_scope = Scope {
            columns: Rc::new(NameList::new(captures.clone())),
            ..Scope::empty()
        };
        let outer_correlation = self
            .correlation
            .replace(Rc::new(CorrelationScope::new(capture_scope)));
        let outer_captures = std::mem::replace(&mut self.graph_call_captures, captures);
        let resolved = self.resolve_graph_operator_list(
            graph.as_ref(),
            ops,
            WorkingTable {
                scan: r::Scan::SingleRow,
                names: Vec::new(),
                names_span: query.span,
            },
        );
        self.correlation = outer_correlation;
        self.graph_call_captures = outer_captures;
        let resolved = resolved?;

        let mut names = input.names;
        names.extend(resolved.names);
        self.reject_graph_output_capture_collisions(&names, input.names_span)?;
        check_unambiguous(&names, call.subquery.span)?;
        let mut column_list = input.scan.column_list().to_vec();
        column_list.extend(resolved.scan.column_list().iter().cloned());
        let subquery_columns = resolved.scan.column_list().to_vec();
        Ok(WorkingTable {
            scan: r::Scan::GraphCall(r::GraphCallScan {
                optional: call.optional,
                subquery: Box::new(r::Scan::GraphTable(r::GraphTableScan {
                    property_graph: graph,
                    input_scan: Box::new(resolved.scan),
                    shape_expr_list: Vec::new(),
                    column_list: subquery_columns,
                })),
                input_scan: Box::new(input.scan),
                parameter_list: parameters,
                column_list,
            }),
            names,
            names_span: input.names_span,
        })
    }
}
