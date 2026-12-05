use std::borrow::Cow;
use std::rc::Rc;
use std::sync::Arc;

use crate::ast;
use crate::catalog::PropertyGraph;
use crate::error::{AnalysisKind, Error, Result};
use crate::resolved as r;
use crate::types::Type;

use super::super::GRAPH_TABLE_PRODUCER;
use super::{GraphProjection, WorkingTable, advanced_grouping_span, check_unambiguous};
use crate::analyzer::functions::array_element_collation;
use crate::analyzer::set_op::{ProducingExprs, operation_type};
use crate::analyzer::{Analyzer, NamedColumn, types};

impl Analyzer<'_> {
    pub(super) fn resolve_graph_with(
        &mut self,
        with_op: &ast::GqlWith,
        input: WorkingTable,
    ) -> Result<WorkingTable> {
        if let Some(span) = advanced_grouping_span(&with_op.select) {
            return Err(Error::invalid_clause(
                Some(span),
                "WITH does not support ROLLUP, CUBE, or GROUPING SETS",
            ));
        }

        self.resolve_graph_return(
            &ast::GqlReturn {
                select: with_op.select.clone(),
                order_by_and_page: None,
                span: with_op.span,
            },
            input,
            GraphProjection::With,
        )
    }

    pub(super) fn resolve_graph_for(
        &mut self,
        for_op: &ast::GqlFor,
        input: WorkingTable,
    ) -> Result<WorkingTable> {
        let scope = self.graph_scope(&input.names);
        let array = self.in_context(crate::analyzer::ExprContext::clause("FOR"), |analyzer| {
            analyzer.resolve_expr(&for_op.expr, &scope)
        })?;
        let Type::Array(element_type) = array.ty() else {
            return Err(Error::type_mismatch(
                Some(for_op.expr.span()),
                "Expression in graph FOR operator must be of type ARRAY ",
            ));
        };
        let element_type = (**element_type).clone();
        self.reject_graph_capture_redeclaration(&for_op.name.name, for_op.name.span)?;

        let element_name: Arc<str> = for_op.name.name.as_str().into();
        let element = self.new_column_with_collation(
            GRAPH_TABLE_PRODUCER,
            Arc::clone(&element_name),
            element_type,
            array_element_collation(array.value_collation()),
        );
        let mut names = input.names;
        names.push(NamedColumn::explicit(element_name, element.clone()));

        let offset = if let Some(with_offset) = &for_op.with_offset {
            let (name, span): (&str, crate::Span) = match &with_offset.alias {
                Some(alias) => (&alias.name.name, alias.name.span),
                None => ("offset", with_offset.span),
            };
            self.reject_graph_capture_redeclaration(name, span)?;
            let name: Arc<str> = name.into();
            let column = self.new_column(GRAPH_TABLE_PRODUCER, Arc::clone(&name), Type::Int64);
            names.push(NamedColumn::explicit(name, column.clone()));
            Some(column)
        } else {
            None
        };
        check_unambiguous(&names, for_op.span)?;

        let mut column_list = input.scan.column_list().to_vec();
        column_list.push(element.clone());
        column_list.extend(offset.iter().cloned());
        Ok(WorkingTable {
            scan: r::Scan::Array(Box::new(r::ArrayScan {
                hint_list: Vec::new(),
                input: Some(r::ScanSpine::new(input.scan)),
                array_expr_list: vec![array],
                element_column_list: vec![element],
                array_offset_column: offset,
                join_expr: None,
                is_outer: false,
                column_list,
            })),
            names,
            names_span: for_op.span,
        })
    }

    pub(super) fn resolve_graph_sample(
        &mut self,
        sample_op: &ast::GqlSample,
        input: WorkingTable,
    ) -> Result<WorkingTable> {
        let mut resolved = self.resolve_graph_sample_clause(&sample_op.sample, input)?;
        resolved.names_span = sample_op.span;
        for named in &resolved.names {
            self.reject_graph_capture_redeclaration(&named.name, sample_op.span)?;
        }
        Ok(resolved)
    }

    pub(in crate::analyzer::graph) fn resolve_graph_table_postfix(
        &mut self,
        postfix: &[ast::PostfixTableOperator],
        mut input: WorkingTable,
    ) -> Result<WorkingTable> {
        for operator in postfix {
            input = match operator {
                ast::PostfixTableOperator::Sample(sample) => {
                    self.resolve_graph_sample_clause(sample, input)?
                }
                ast::PostfixTableOperator::MatchRecognize(_) => {
                    return Err(Error::unsupported("MATCH_RECOGNIZE resolution"));
                }
            };
        }
        Ok(input)
    }

    fn resolve_graph_sample_clause(
        &mut self,
        sample: &ast::SampleClause,
        input: WorkingTable,
    ) -> Result<WorkingTable> {
        let scope = self.graph_scope(&input.names);
        let (scan, scope) = self.resolve_tablesample(sample, input.scan, scope)?;
        Ok(WorkingTable {
            scan,
            names: Rc::unwrap_or_clone(scope.columns).into_entries(),
            names_span: input.names_span,
        })
    }

    pub(super) fn resolve_graph_set_operation(
        &mut self,
        property_graph: &dyn PropertyGraph,
        set_op: &ast::GqlSetOperation,
        input: WorkingTable,
    ) -> Result<WorkingTable> {
        let first = set_op
            .metadata
            .first()
            .expect("a graph set operation has metadata");
        for metadata in &set_op.metadata {
            if let Some(propagation) = &metadata.column_propagation {
                return Err(Error::analysis_of(
                    AnalysisKind::FeatureNotEnabled,
                    Some(propagation.span),
                    "Gql set operation does not support column propagation mode",
                ));
            }
            if metadata.op != first.op || metadata.all_or_distinct != first.all_or_distinct {
                return Err(Error::invalid_clause(
                    Some(metadata.op_span),
                    "Gql set operation must have the same set operation type",
                ));
            }
        }
        let op_type = operation_type(first);
        let mut branches = Vec::with_capacity(set_op.inputs.len());
        for branch in &set_op.inputs {
            let resolved = self.resolve_graph_operator_list(
                property_graph,
                branch,
                WorkingTable {
                    scan: input.scan.clone(),
                    names: input.names.clone(),
                    names_span: input.names_span,
                },
            )?;
            self.recorded_column_access
                .extend(resolved.names.iter().map(|named| named.column.id));
            branches.push(resolved);
        }

        let final_names = align_graph_set_branches(&mut branches, first.op_span)?;
        let supertypes = graph_set_column_supertypes(set_op, &branches, &final_names, op_type)?;

        let column_list: Vec<r::ResolvedColumn> = final_names
            .iter()
            .zip(&supertypes)
            .map(|(name, ty)| self.new_column("$graph_set_op", Arc::clone(name), ty.clone()))
            .collect();
        self.recorded_column_access
            .extend(column_list.iter().map(|column| column.id));
        let mut input_item_list = Vec::with_capacity(branches.len());
        for (index, branch) in branches.into_iter().enumerate() {
            input_item_list.push(self.cast_graph_set_branch(
                branch,
                &final_names,
                &supertypes,
                index,
            )?);
        }
        let names = column_list
            .iter()
            .cloned()
            .map(NamedColumn::explicit_of)
            .collect();
        Ok(WorkingTable {
            scan: r::Scan::SetOperation(r::SetOperationScan {
                hint_list: Vec::new(),
                op_type,
                column_match_mode: r::SetOperationColumnMatchMode::Corresponding,
                column_propagation_mode: r::SetOperationColumnPropagationMode::Strict,
                input_item_list,
                column_list,
            }),
            names,
            names_span: set_op.span,
        })
    }

    fn cast_graph_set_branch(
        &mut self,
        mut branch: WorkingTable,
        final_names: &[Arc<str>],
        supertypes: &[Type],
        query_index: usize,
    ) -> Result<r::SetOperationItem> {
        let mut output_column_list = Vec::with_capacity(final_names.len());
        let mut cast_exprs = Vec::new();
        let cast_producer = format!("$graph_set_op{}_cast", query_index + 1);
        let arguments = graph_producing_exprs(&branch.scan);

        for ((name, named), target) in final_names.iter().zip(&branch.names).zip(supertypes) {
            if named.column.ty == *target {
                output_column_list.push(named.column.clone());
                continue;
            }

            let argument = arguments.argument_of(&named.column);
            let expr = if types::is_untyped_null(&argument) {
                types::lit(r::Value::Null, target.clone())
            } else {
                let source = if matches!(argument.as_ref(), r::Expr::Literal { .. }) {
                    argument.into_owned()
                } else {
                    r::Expr::local_column_ref(named.column.clone())
                };
                types::add_cast_or_convert_literal(source, target, self.fold_env(), None)?
            };
            let casted = self.new_column(cast_producer.as_str(), Arc::clone(name), target.clone());
            self.recorded_column_access.insert(casted.id);
            output_column_list.push(casted.clone());
            cast_exprs.push(r::ComputedColumn {
                column: casted,
                expr,
            });
        }

        attach_graph_projection(&mut branch.scan, cast_exprs, output_column_list.clone());
        Ok(r::SetOperationItem {
            scan: r::ScanSpine::new(branch.scan),
            output_column_list,
        })
    }
}

fn graph_set_column_supertypes(
    set_op: &ast::GqlSetOperation,
    branches: &[WorkingTable],
    final_names: &[Arc<str>],
    op_type: r::SetOperationType,
) -> Result<Vec<Type>> {
    let producing: Vec<ProducingExprs<'_>> = branches
        .iter()
        .map(|branch| graph_producing_exprs(&branch.scan))
        .collect();
    let mut supertypes = Vec::with_capacity(final_names.len());
    for (index, name) in final_names.iter().enumerate() {
        let arguments: Vec<Cow<'_, r::Expr>> = branches
            .iter()
            .zip(&producing)
            .map(|(branch, producing)| producing.argument_of(&branch.names[index].column))
            .collect();
        let refs: Vec<&r::Expr> = arguments.iter().map(AsRef::as_ref).collect();
        supertypes.push(types::set_operation_column_supertype(
            &refs,
            name,
            op_type,
            set_op.inputs[1].span,
        )?);
    }
    Ok(supertypes)
}

fn align_graph_set_branches(
    branches: &mut [WorkingTable],
    error_location: crate::Span,
) -> Result<Vec<Arc<str>>> {
    let first_names: Vec<Arc<str>> = branches[0]
        .names
        .iter()
        .map(|named| Arc::clone(&named.name))
        .collect();
    for (index, branch) in branches.iter_mut().enumerate().skip(1) {
        let aligned = (branch.names.len() == first_names.len())
            .then(|| {
                first_names
                    .iter()
                    .map(|name| {
                        branch
                            .names
                            .iter()
                            .find(|candidate| candidate.name.eq_ignore_ascii_case(name))
                            .cloned()
                    })
                    .collect::<Option<Vec<NamedColumn>>>()
            })
            .flatten();
        let Some(aligned) = aligned else {
            let first = first_names
                .iter()
                .map(AsRef::as_ref)
                .collect::<Vec<_>>()
                .join(", ");
            let current = branch
                .names
                .iter()
                .map(|named| named.name.as_ref())
                .collect::<Vec<_>>()
                .join(", ");
            return Err(Error::invalid_clause(
                Some(error_location),
                format!(
                    "GQL set operation requires all input queries to have identical column \
                     names, but the first query has [{first}] and query {} has [{current}]",
                    index + 1
                ),
            ));
        };
        branch.names = aligned;
    }
    Ok(first_names)
}

fn graph_producing_exprs(scan: &r::Scan) -> ProducingExprs<'_> {
    ProducingExprs::of(match scan {
        r::Scan::GraphLinear(linear) => linear.scan_list.last().unwrap_or(scan),
        _ => scan,
    })
}

fn attach_graph_projection(
    scan: &mut r::Scan,
    exprs: Vec<r::ComputedColumn>,
    column_list: Vec<r::ResolvedColumn>,
) {
    match scan {
        r::Scan::GraphLinear(linear) => {
            if !exprs.is_empty() {
                let tail = linear
                    .scan_list
                    .last_mut()
                    .expect("a graph set-operation branch has a RETURN scan");
                let input = std::mem::replace(tail, r::Scan::SingleRow);
                *tail = crate::analyzer::project_scan(input, exprs, column_list.clone());
            }
            linear.column_list = column_list;
        }
        _ if exprs.is_empty() => {}
        _ => {
            let input = std::mem::replace(scan, r::Scan::SingleRow);
            *scan = crate::analyzer::project_scan(input, exprs, column_list);
        }
    }
}
