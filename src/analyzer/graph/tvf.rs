use crate::ascii::EqIgnoreCase as _;
use std::collections::HashSet;
use std::rc::Rc;

use crate::ascii::NameSet;
use crate::ast;
use crate::error::{Error, Result};
use crate::lexer::keyword::to_identifier_literal;
use crate::resolved as r;
use crate::resolved::visit::{NodeMut, VisitableMut};

use super::super::expr::subquery::free_columns;
use super::super::{Analyzer, NamedColumn, Scope};
use super::operator::WorkingTable;
use super::operator::check_unambiguous;

impl Analyzer<'_> {
    pub(super) fn resolve_graph_named_call(
        &mut self,
        call: &ast::GqlNamedCall,
        input: WorkingTable,
    ) -> Result<WorkingTable> {
        if call.optional && input.scan.column_list().is_empty() {
            return Err(Error::invalid_clause(
                Some(call.span),
                "OPTIONAL CALL is not supported on an input with no columns defined",
            ));
        }
        if let Some(per) = &call.per {
            if !per.names.is_empty() {
                return Err(Error::invalid_clause(
                    Some(per.span),
                    "CALL PER() TVF must have an empty list of arguments",
                ));
            }
            if call.optional {
                return Err(Error::invalid_clause(
                    Some(call.span),
                    "OPTIONAL on CALL PER() with an empty list is not supported",
                ));
            }
            if input.scan.column_list().is_empty() {
                return Err(Error::invalid_clause(
                    Some(call.span),
                    "The input table to a CALL PER() TVF must have at least one column",
                ));
            }
            let argument_scope = Scope {
                alias_errors: Rc::new(
                    input
                        .names
                        .iter()
                        .map(|named| {
                            (
                                named.name.to_string(),
                                format!(
                                    "Name '{}', defined in the current scope, cannot be used as a TVF argument in a CALL PER() with an empty list",
                                    named.name
                                )
                                .into(),
                            )
                        })
                        .collect(),
                ),
                ..Scope::empty()
            };
            let (scan, tvf_names) = self.resolve_tvf_with_input_relation(
                &call.tvf,
                input.scan,
                input.names,
                &argument_scope,
            )?;
            self.recorded_column_access
                .extend(scan.column_list().iter().map(|column| column.id));
            let names = yield_names(call, &tvf_names)?;
            let mut seen = NameSet::default();
            for named in &names {
                if super::super::is_internal_alias(&named.name) {
                    return Err(Error::invalid_clause(
                        Some(call.tvf.span),
                        "Anonymous column name in CALL PER() TVF output",
                    ));
                }
                if !seen.insert(&named.name) {
                    return Err(Error::duplicate_name(
                        Some(call.tvf.span),
                        format!(
                            "Duplicate column name in CALL PER() TVF output: {}",
                            named.name
                        ),
                    ));
                }
            }
            self.reject_graph_output_capture_collisions(&names, call.span)?;
            return Ok(WorkingTable {
                scan,
                names,
                names_span: call.span,
            });
        }

        let scope = self.graph_scope(&input.names);
        let (mut subquery, tvf_names) = self.resolve_tvf(&call.tvf, &scope)?;
        self.recorded_column_access
            .extend(subquery.column_list().iter().map(|column| column.id));
        let names = yield_names(call, &tvf_names)?;
        self.reject_graph_output_capture_collisions(&names, call.span)?;
        check_unambiguous(&names, call.span)?;

        let input_ids: HashSet<usize> = input.scan.column_list().iter().map(|c| c.id).collect();
        let parameters: Vec<_> = free_columns(&subquery)
            .into_iter()
            .map(|column| r::KeyColumnRef {
                is_correlated: !input_ids.contains(&column.id),
                column: column.clone(),
            })
            .collect();
        mark_parameter_references_correlated(&mut subquery, &parameters);
        let mut output_names = input.names;
        output_names.extend(names);
        check_unambiguous(&output_names, call.span)?;

        let mut column_list = input.scan.column_list().to_vec();
        column_list.extend(subquery.column_list().iter().cloned());
        Ok(WorkingTable {
            scan: r::Scan::GraphCall(r::GraphCallScan {
                optional: call.optional,
                subquery: Box::new(subquery),
                input_scan: Box::new(input.scan),
                parameter_list: parameters,
                column_list,
            }),
            names: output_names,
            names_span: input.names_span,
        })
    }
}

fn yield_names(call: &ast::GqlNamedCall, names: &[NamedColumn]) -> Result<Vec<NamedColumn>> {
    let Some(yield_items) = &call.yield_items else {
        return Ok(names.to_vec());
    };
    let mut yielded = Vec::with_capacity(yield_items.items.len());
    for item in &yield_items.items {
        let matches: Vec<&NamedColumn> = names
            .iter()
            .filter(|named| named.name.eq_ignore_case(&item.name.name))
            .collect();
        let source = match &matches[..] {
            [source] => *source,
            [] => {
                return Err(Error::name_not_found(
                    Some(item.name.span),
                    format!(
                        "Name {} not found in the TVF output",
                        to_identifier_literal(&item.name.name)
                    ),
                ));
            }
            [_, ..] => return Err(super::ambiguous_name(item.name.span, &item.name.name)),
        };
        let (name, location) = match &item.alias {
            Some(alias) => (alias.name.name.as_str(), alias.span),
            None => (item.name.name.as_str(), item.name.span),
        };
        if yielded
            .iter()
            .any(|previous: &NamedColumn| previous.name.eq_ignore_case(name))
        {
            return Err(Error::duplicate_name(
                Some(location),
                format!(
                    "Name {} is already specified in the TVF output",
                    to_identifier_literal(name)
                ),
            ));
        }
        yielded.push(NamedColumn::as_explicit_as(
            source,
            name,
            source.column.clone(),
        ));
    }
    Ok(yielded)
}

fn mark_parameter_references_correlated(subquery: &mut r::Scan, parameters: &[r::KeyColumnRef]) {
    let ids: HashSet<usize> = parameters
        .iter()
        .map(|parameter| parameter.column.id)
        .collect();
    subquery.for_each_node_mut(|node| match node {
        NodeMut::Expr(r::Expr::ColumnRef {
            column,
            is_correlated,
        }) => *is_correlated |= ids.contains(&column.id),
        NodeMut::Expr(r::Expr::SubqueryExpr(nested)) => {
            for parameter in &mut nested.parameter_list {
                parameter.is_correlated |= ids.contains(&parameter.column.id);
            }
        }
        _ => {}
    });
}
