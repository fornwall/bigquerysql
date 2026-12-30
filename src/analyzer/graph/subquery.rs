use std::rc::Rc;
use std::sync::Arc;

use crate::ast;
use crate::error::{Error, Result, Span};
use crate::lexer::keyword::to_identifier_literal;
use crate::resolved as r;
use crate::types::Type;

use super::super::expr::subquery::sort_parameters;
use super::super::scope::{CorrelationScope, Lookup};
use super::super::{Analyzer, NamedColumn, Scope, project_scan, shared_names};
use super::operator::{WorkingTable, check_unambiguous};
use super::{GRAPH_TABLE_PRODUCER, ambiguous_name};

impl Analyzer<'_> {
    pub(crate) fn resolve_graph_pattern_exists_subquery(
        &mut self,
        query: &ast::GqlGraphPatternQuery,
    ) -> Result<(r::Scan, Scope)> {
        self.in_graph(query.graph.as_ref(), query.span, |analyzer| {
            let (mut pattern, _) = analyzer.resolve_graph_pattern(&query.pattern, &[])?;
            pattern.input_scan = Some(Box::new(r::Scan::SingleRow));
            Ok(analyzer.finish_exists_graph_scan(r::Scan::GraphPattern(pattern)))
        })
    }

    pub(crate) fn resolve_graph_linear_exists_subquery(
        &mut self,
        query: &ast::GqlLinearOpsQuery,
    ) -> Result<(r::Scan, Scope)> {
        self.in_graph(query.graph.as_ref(), query.span, |analyzer| {
            let input = WorkingTable::single_row(query.span);
            let resolved = analyzer.resolve_graph_operator_list(&query.ops, input)?;
            Ok(analyzer.finish_exists_graph_scan(resolved.scan))
        })
    }

    fn finish_exists_graph_scan(&mut self, input: r::Scan) -> (r::Scan, Scope) {
        let name: Arc<str> = "literal_true".into();
        let literal = r::Expr::literal(r::Value::Bool(true), Type::Bool);
        let computed = self.compute_column(GRAPH_TABLE_PRODUCER, Arc::clone(&name), literal);
        let column = computed.column.clone();
        self.recorded_column_access.insert(column.id);

        let project = project_scan(
            r::Scan::GraphRef(r::GraphRefScan {
                column_list: input.column_list().to_vec(),
            }),
            vec![computed],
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
        let names = shared_names([NamedColumn::implicit(name, column)]);
        (self.graph_table_scan(linear), self.scope_of(names))
    }

    pub(super) fn resolve_graph_inline_call(
        &mut self,
        call: &ast::GqlInlineSubqueryCall,
        input: WorkingTable,
    ) -> Result<WorkingTable> {
        let ast::QueryBody::Gql(gql) = &call.subquery.body else {
            unreachable!("the parser reads a graph query in the braces of a CALL");
        };
        let query = &gql.graph_table;
        if let Some(graph) = &query.graph {
            reject!(graph.span, "CALL subquery cannot specify a graph reference");
        }
        if call.partitioning {
            reject!(query.span, "CALL PER on a subquery is not supported");
        }
        let Some(capture_list) = &call.names else {
            reject!(
                call.subquery.span,
                "CALL with a subquery requires a name capture list"
            );
        };
        let ast::GraphTableBody::Block(ops) = &query.body else {
            unreachable!("only GRAPH_TABLE has a lone MATCH");
        };
        if call.optional {
            input.reject_optional_call_without_columns(call.span)?;
        }

        let scope = self.scope_of(Rc::clone(&input.names));
        let mut captures = Vec::with_capacity(capture_list.len());
        let mut parameters = Vec::with_capacity(capture_list.len());
        for name in capture_list {
            let found = scope.lookup(&name.name);
            let identifier = || to_identifier_literal(&name.name);
            let captured = match found {
                Lookup::Ambiguous => return Err(ambiguous_name(name.span, &name.name)),
                Lookup::AccessError(message) => reject!(name.span, "{message}"),
                Lookup::NotFound => {
                    return Err(Error::name_not_found(
                        name.span,
                        format!("Unrecognized name {}", identifier()),
                    ));
                }
                found => match found.column() {
                    Some(captured) => captured,
                    None => reject!(name.span, "Not a column: {}", identifier()),
                },
            };
            let name = name.as_str();
            captures.push(NamedColumn::as_explicit_as(
                captured,
                name,
                captured.column.clone(),
            ));
            parameters.push(r::KeyColumnRef {
                column: captured.column.clone(),
                is_correlated: self.is_correlated_column(&captured.column),
            });
        }
        sort_parameters(&mut parameters);

        let capture_scope = Scope {
            columns: shared_names(captures.iter().cloned()),
            ..Scope::default()
        };
        let outer_captures = std::mem::replace(&mut self.graph.call_captures, captures);
        let resolved = self.correlated_to(capture_scope, |analyzer| {
            analyzer.resolve_graph_operator_list(ops, WorkingTable::single_row(query.span))
        });
        self.graph.call_captures = outer_captures;
        let resolved = resolved?;

        let mut names = input.names;
        Rc::make_mut(&mut names).extend(resolved.names.iter().cloned());
        self.reject_graph_output_capture_collisions(&names, input.names_span)?;
        check_unambiguous(&names, call.subquery.span)?;
        let subquery = self.graph_table_scan(resolved.scan);
        Ok(WorkingTable {
            scan: graph_call_scan(call.optional, input.scan, subquery, parameters),
            names,
            names_span: input.names_span,
        })
    }
}

impl Analyzer<'_> {
    /// What `resolve` gives where the queries that it resolves read the columns of `scope`.
    pub(super) fn correlated_to<T>(
        &mut self,
        scope: Scope,
        resolve: impl FnOnce(&mut Self) -> T,
    ) -> T {
        let outer = (self.correlation).replace(Rc::new(CorrelationScope::new(scope)));
        let resolved = resolve(self);
        self.correlation = outer;
        resolved
    }
}

impl WorkingTable {
    pub(super) fn reject_optional_call_without_columns(&self, call_span: Span) -> Result<()> {
        if !self.scan.column_list().is_empty() {
            return Ok(());
        }
        Err(invalid!(
            call_span,
            "OPTIONAL CALL is not supported on an input with no columns defined"
        ))
    }
}

pub(super) fn graph_call_scan(
    optional: bool,
    input: r::Scan,
    subquery: r::Scan,
    parameter_list: Vec<r::KeyColumnRef>,
) -> r::Scan {
    let mut column_list = input.column_list().to_vec();
    column_list.extend(subquery.column_list().iter().cloned());
    r::Scan::GraphCall(r::GraphCallScan {
        optional,
        subquery: Box::new(subquery),
        input_scan: Box::new(input),
        parameter_list,
        column_list,
    })
}
