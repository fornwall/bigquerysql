use super::by_name::{BranchNames, names_from_branches, reject_value_tables};
use super::{
    Branch, CombinedBranches, Inputs, SetOperationSyntax, computed_exprs, mismatched_column_count,
    operation_type, pipe_input_span, set_operation_scan, validate_operators, value_of,
};
use crate::analyzer::query::QueryRole;
use crate::analyzer::types::implicitly_coerces_to;
use crate::analyzer::with::{NamedSubquery, RecursiveRefInfo, SubqueryName, SubqueryState};
use crate::analyzer::{Analyzer, NamedColumn, functions};
use crate::ascii::EqIgnoreCase as _;
use crate::ast;
use crate::error::{Error, Result, Span};
use crate::lexer::keyword::to_identifier_literal;
use crate::resolved as r;
use crate::types::Collation;

impl Analyzer<'_> {
    pub(in crate::analyzer) fn resolve_recursive_query(
        &mut self,
        name: &SubqueryName,
        query: &ast::Query,
        unique_alias: String,
    ) -> Result<(r::Scan, Vec<NamedColumn>)> {
        let syntax = recursive_union(query)?;
        self.with_clauses
            .subqueries
            .push(NamedSubquery::in_non_recursive_term(
                name.clone(),
                unique_alias.clone(),
            ));
        let op_type = operation_type(syntax.first());
        let by_name = syntax.first().column_match.is_some();
        let mut seeds = Vec::new();
        if let Inputs::Pipe(arguments) = syntax.inputs {
            let (scan, names) = self.resolve_query_names(
                query,
                &format!("{}1", op_type.producer()),
                QueryRole::Nested,
                &query.pipe_operators[..query.pipe_operators.len() - 1],
            )?;
            if let Some(extra) = arguments.get(1) {
                return Err(Error::invalid_clause(
                    Some(pipe_input_span(extra)),
                    "The final UNION in a recursive query is the recursive term and must have \
                     only one query argument",
                ));
            }
            seeds.push(Branch::new((scan, names.into_columns())));
        }
        validate_operators(&syntax, true)?;
        let hint_list = self.resolve_hint(syntax.first().hint.as_ref())?;
        let recursive_input = syntax.inputs.len() - 1;
        for index in 0..recursive_input {
            seeds.push(self.resolve_set_operation_input(syntax.inputs, index, op_type)?);
        }
        let seed_count = seeds.len();
        let CombinedBranches {
            items: mut seeds,
            column_list,
            namelist,
        } = self.combine_branches(&syntax, seeds, op_type)?;
        let non_recursive_term = if seed_count == 1 {
            seeds.pop().expect("one seed item")
        } else {
            self.union_of_seeds(&syntax, seeds, &column_list, op_type)
        };

        let active = self
            .with_clauses
            .subqueries
            .last_mut()
            .expect("the recursive placeholder was just inserted");
        active.column_list.clone_from(&column_list);
        active.namelist.clone_from(&namelist);
        active.state = SubqueryState::RecursiveTerm;

        let first_reference = self.with_clauses.recursive_refs.len();
        let mut branch =
            self.resolve_set_operation_input(syntax.inputs, recursive_input, op_type)?;
        self.with_clauses
            .subqueries
            .last_mut()
            .expect("the active recursive entry remains registered")
            .state = SubqueryState::Resolved;
        validate_recursive_term(
            &branch.scan,
            &self.with_clauses.recursive_refs[first_reference..],
            &unique_alias,
        )?;

        let at = syntax.branch_span(seed_count);
        if by_name {
            let names = [
                BranchNames::new(0, &namelist),
                BranchNames::new(seed_count, &branch.namelist),
            ];
            reject_value_tables(&syntax, &names)?;
            names_from_branches(&syntax, &names)?;
            let positions = namelist
                .iter()
                .map(|column| names[1].position(&column.name));
            branch.positions = Some(positions.collect());
        } else if branch.namelist.len() != column_list.len() {
            return Err(mismatched_column_count(
                at,
                op_type,
                &syntax,
                &namelist,
                (seed_count, &branch.namelist),
            ));
        }
        reject_uncoercible_recursive_columns(&branch, &namelist, at)?;
        self.recorded_column_access
            .extend(branch.namelist.iter().map(|c| c.column.id));
        let producer = format!("{}{}_cast", op_type.producer(), seed_count + 1);
        let recursive_term = self.cast_branch(branch, &column_list, &producer)?;
        let recursive_term = self.finish_item(recursive_term, &column_list);
        check_recursive_scan_collations(
            syntax.span,
            at,
            &column_list,
            &recursive_term.output_column_list,
        )?;

        let recursive = r::Scan::Recursive(Box::new(r::RecursiveScan {
            hint_list,
            op_type: match syntax.first().all_or_distinct.kind {
                ast::AllOrDistinct::All => r::RecursiveSetOperationType::UnionAll,
                ast::AllOrDistinct::Distinct => r::RecursiveSetOperationType::UnionDistinct,
            },
            non_recursive_term: Box::new(non_recursive_term),
            recursive_term: Box::new(recursive_term),
            column_list,
        }));
        Ok((recursive, namelist))
    }

    /// The UNION of a recursive query's non-recursive terms.
    fn union_of_seeds(
        &mut self,
        syntax: &SetOperationSyntax<'_>,
        seeds: Vec<r::SetOperationItem>,
        column_list: &[r::ResolvedColumn],
        op_type: r::SetOperationType,
    ) -> r::SetOperationItem {
        let columns: Vec<r::ResolvedColumn> = column_list
            .iter()
            .map(|column| {
                self.new_column_with_collation(
                    op_type.producer(),
                    column.name.clone(),
                    column.ty.clone(),
                    column.collation.clone(),
                )
            })
            .collect();
        self.recorded_column_access
            .extend(columns.iter().map(|column| column.id));
        let scan = set_operation_scan(syntax, op_type, Vec::new(), seeds, columns.clone());
        r::SetOperationItem {
            scan: r::ScanSpine::new(scan),
            output_column_list: columns,
        }
    }
}

/// The UNION that a recursive query must consist of.
fn recursive_union(query: &ast::Query) -> Result<SetOperationSyntax<'_>> {
    let order_by = query.order_by.as_ref().map(|c| (c.span, "ORDER BY"));
    let limit = query.limit_offset.as_ref().map(|c| (c.span, "LIMIT"));
    if let Some((at, clause)) = order_by.or(limit) {
        return Err(Error::invalid_clause(
            Some(at),
            format!("A recursive query may not use {clause}"),
        ));
    }
    let syntax = match (query.pipe_operators.last(), &query.body) {
        (Some(last), _) => match &last.kind {
            ast::PipeOperatorKind::SetOperation { metadata, inputs } => {
                Some(SetOperationSyntax::pipe(metadata, inputs, last.span))
            }
            _ => None,
        },
        (None, ast::QueryBody::SetOperation(op)) => Some(SetOperationSyntax::standard(op)),
        (None, _) => None,
    };
    syntax
        .filter(|syntax| syntax.first().op.kind == ast::SetOpType::Union)
        .ok_or_else(|| {
            Error::invalid_clause(
                Some(query.span),
                "Recursive query does not have the form <non-recursive-term> UNION \
                 [ALL|DISTINCT] <recursive-term> or the pipe form <non-recursive-term> |> UNION \
                 [ALL|DISTINCT] <recursive-term>",
            )
        })
}

/// Rejects a column of the recursive term that does not coerce to its column in the
/// non-recursive term.
fn reject_uncoercible_recursive_columns(
    branch: &Branch,
    non_recursive: &[NamedColumn],
    at: Span,
) -> Result<()> {
    let computed = computed_exprs(&branch.scan);
    let names = branch
        .positions
        .is_some()
        .then(|| BranchNames::new(0, non_recursive));
    for (index, column) in branch.namelist.iter().enumerate() {
        let (source_label, target, target_label) = match &names {
            Some(names) => {
                let target = &non_recursive[names
                    .position(&column.name)
                    .expect("strict name matching established every recursive column")];
                let label = to_identifier_literal(&target.name);
                (to_identifier_literal(&column.name), target, label)
            }
            None => {
                let label = (index + 1).to_string();
                (label.clone(), &non_recursive[index], label)
            }
        };
        let value = value_of(&computed, &column.column);
        if !implicitly_coerces_to(&value, &target.column.ty)? {
            return Err(Error::type_mismatch(
                Some(at),
                format!(
                    "Cannot coerce type ({}) of column {source_label} in the recursive term to \
                     type ({}) of column {target_label} in non-recursive term",
                    value.ty(),
                    target.column.ty,
                ),
            ));
        }
    }
    Ok(())
}

fn check_recursive_scan_collations(
    scan_at: Span,
    recursive_at: Span,
    non_recursive: &[r::ResolvedColumn],
    recursive: &[r::ResolvedColumn],
) -> Result<()> {
    let pairs = || non_recursive.iter().zip(recursive).enumerate();
    for (index, (seed, term)) in pairs() {
        let mut merged = Collation::Unspecified;
        functions::merge_collation(&mut merged, &seed.collation)
            .expect("the first item merges into an empty annotation map without conflicting");
        if let Err((incoming, accumulated)) =
            functions::merge_collation(&mut merged, &term.collation)
        {
            return Err(Error::type_mismatch(
                Some(scan_at),
                format!(
                    "Collation conflict: \"{}\" vs. \"{}\"; in column {}, item 2 of recursive scan",
                    functions::scalar_collation_name(&incoming),
                    functions::scalar_collation_name(&accumulated),
                    index + 1,
                ),
            ));
        }
    }
    for (index, (seed, term)) in pairs() {
        if seed.collation != term.collation {
            return Err(Error::type_mismatch(
                Some(recursive_at),
                format!(
                    "Collation conflict: \"{}\" vs. \"{}\"; in column {} of recursive scan",
                    functions::annotation_map_debug(&seed.collation),
                    functions::annotation_map_debug(&term.collation),
                    index + 1,
                ),
            ));
        }
    }
    Ok(())
}

/// A construct a recursive reference may not appear inside. When a reference sits inside
/// several, the error names the one declared first.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum RecursionBarrier {
    NestedWithEntry,
    SubqueryExpr,
    SetopDistinct,
    Sample,
    OrderBy,
    Limit,
    TvfArgument,
    ExceptRhs,
}

impl RecursionBarrier {
    fn message(self, table: &str) -> String {
        let message = match self {
            Self::NestedWithEntry => {
                return format!(
                    "Table '{table}' must not be recursively referenced from inside an inner \
                     recursive query"
                );
            }
            Self::SubqueryExpr => {
                "A recursive reference from inside an expression subquery is not allowed"
            }
            Self::SetopDistinct => {
                "A subquery containing a recursive reference must not use INTERSECT, UNION, or \
                 EXCEPT with the DISTINCT modifier"
            }
            Self::Sample => {
                "A subquery containing a recursive reference must not use the TABLESAMPLE operator"
            }
            Self::OrderBy => {
                "A subquery containing a recursive reference must not contain an ORDER BY clause"
            }
            Self::Limit => "A query containing a recursive reference must not use a LIMIT clause",
            Self::TvfArgument => {
                "A query containing a recursive reference must not be used as an argument to a \
                 table-valued function"
            }
            Self::ExceptRhs => {
                "A subquery containing a recursive reference must not be used as the right \
                 operand of EXCEPT"
            }
        };
        message.to_string()
    }

    /// The first declared of this and the barriers a walk already passed.
    fn within(self, passed: Option<Self>) -> Option<Self> {
        Some(passed.map_or(self, |passed| passed.min(self)))
    }
}

fn validate_recursive_term(
    scan: &r::Scan,
    references: &[RecursiveRefInfo],
    recursive_query_name: &str,
) -> Result<()> {
    use r::visit::Node;

    let mut seen_recursive_reference = false;
    let mut stack = vec![(Node::Scan(scan), None::<RecursionBarrier>)];
    let mut children = Vec::new();
    while let Some((node, passed)) = stack.pop() {
        let entered = match node {
            Node::Scan(r::Scan::RecursiveRef(reference)) => {
                let first_column_id = reference
                    .column_list
                    .first()
                    .expect("a recursive reference has at least one column")
                    .id;
                let info = references
                    .iter()
                    .find(|info| info.first_column_id == first_column_id)
                    .expect("every RecursiveRefScan has analyzer source information");
                let table = &info.sql_name;
                let is_outer = !info
                    .recursive_query_name
                    .eq_ignore_case(recursive_query_name);
                let message = if is_outer {
                    RecursionBarrier::NestedWithEntry.message(table)
                } else if seen_recursive_reference {
                    format!("Multiple recursive references to table '{table}' are not allowed")
                } else if let Some(barrier) = passed {
                    barrier.message(table)
                } else {
                    seen_recursive_reference = true;
                    continue;
                };
                return Err(Error::invalid_clause(Some(info.span), message));
            }
            Node::Scan(r::Scan::Project(project)) => {
                stack.push((Node::Scan(&project.input), passed));
                let exprs = project.exprs.iter().rev().map(Node::ComputedColumn);
                stack.extend(exprs.map(|computed| (computed, passed)));
                continue;
            }
            Node::Scan(r::Scan::Recursive(recursive)) => {
                stack.push((
                    Node::SetOperationItem(&recursive.non_recursive_term),
                    passed,
                ));
                continue;
            }
            Node::Scan(r::Scan::SetOperation(set_op)) => {
                use r::SetOperationType as Op;
                let distinct = matches!(
                    set_op.op_type,
                    Op::UnionDistinct | Op::IntersectDistinct | Op::ExceptDistinct
                );
                for (index, item) in set_op.input_item_list.iter().enumerate().rev() {
                    let passed = if distinct {
                        RecursionBarrier::SetopDistinct.within(passed)
                    } else if set_op.op_type == Op::ExceptAll && index > 0 {
                        RecursionBarrier::ExceptRhs.within(passed)
                    } else {
                        passed
                    };
                    stack.push((Node::SetOperationItem(item), passed));
                }
                continue;
            }
            Node::WithEntry(_) => Some(RecursionBarrier::NestedWithEntry),
            Node::Scan(r::Scan::Sample(_)) => Some(RecursionBarrier::Sample),
            Node::Scan(r::Scan::OrderBy(_)) => Some(RecursionBarrier::OrderBy),
            Node::Scan(r::Scan::LimitOffset(_)) => Some(RecursionBarrier::Limit),
            Node::Expr(r::Expr::SubqueryExpr(_)) => Some(RecursionBarrier::SubqueryExpr),
            Node::TvfArgument(_) => Some(RecursionBarrier::TvfArgument),
            _ => None,
        };
        let passed = entered.map_or(passed, |barrier| barrier.within(passed));
        node.children(&mut children);
        stack.extend(children.drain(..).rev().map(|child| (child, passed)));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::RecursionBarrier as B;

    #[test]
    fn the_first_declared_barrier_is_reported_whatever_order_the_walk_passed_them() {
        let first = |walk: &[B]| {
            walk.iter()
                .fold(None, |passed, barrier| barrier.within(passed))
        };
        assert_eq!(first(&[]), None);
        assert_eq!(
            first(&[B::ExceptRhs, B::OrderBy, B::Limit]),
            Some(B::OrderBy)
        );
        assert_eq!(
            first(&[B::SubqueryExpr, B::NestedWithEntry]),
            Some(B::NestedWithEntry)
        );
    }
}
