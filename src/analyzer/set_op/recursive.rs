use super::by_name::{check_no_value_table, final_column_names_from_branches};
use super::{
    Branch, BranchNames, Matched, WrittenBranches, WrittenSetOperation, format_column_count,
    has_by_name, mismatched_column_count, operation_type, pipe_input_location, propagation_mode,
    resolved_column_match_mode, validate_corresponding, validate_hints,
    validate_identical_operator,
};
use crate::analyzer::query::QueryRole;
use crate::analyzer::types::implicitly_coerces_to;
use crate::analyzer::with::{NamedSubquery, RecursiveRefInfo, SubqueryName};
use crate::analyzer::{Analyzer, NamedColumn, functions};
use crate::ast;
use crate::error::{Error, Result, Span};
use crate::resolved as r;
use crate::types::{Collation, Type};

impl Analyzer<'_> {
    pub(in crate::analyzer) fn resolve_recursive_query(
        &mut self,
        name: &SubqueryName,
        query: &ast::Query,
        unique_alias: String,
    ) -> Result<(r::Scan, Vec<NamedColumn>)> {
        let written = recursive_union(query)?;
        let first = written.first();
        self.with_clauses
            .subqueries
            .push(NamedSubquery::unavailable(
                name.clone(),
                unique_alias.clone(),
            ));
        let op_type = operation_type(first);
        let producer = op_type.producer();
        let (pipe_seed, written_seeds) = match &written.branches {
            WrittenBranches::ThePipeInputAndThen(inputs, _) => {
                let (scan, names) = self.resolve_query_names_with_pipes(
                    query,
                    &format!("{producer}1"),
                    QueryRole::Nested,
                    &query.pipe_operators[..query.pipe_operators.len() - 1],
                )?;
                if let Some(extra) = inputs.get(1) {
                    return Err(Error::invalid_clause(
                        Some(pipe_input_location(extra)),
                        "The final UNION in a recursive query is the recursive term and must have \
                         only one query argument",
                    ));
                }
                let seed = Branch {
                    scan,
                    namelist: names.into_columns(),
                };
                (Some(seed), &[][..])
            }
            WrittenBranches::EveryOneWritten(inputs) => (None, &inputs[..inputs.len() - 1]),
        };
        validate_hints(&written)?;
        for metadata in written.metadata {
            validate_corresponding(metadata)?;
        }
        for metadata in written.metadata {
            validate_match_by_name_for_recursive(metadata)?;
        }
        validate_identical_operator(&written, first)?;
        let hint_list = self.resolve_hint(first.hint.as_ref())?;

        let recursive_op_type = match first.all_or_distinct {
            ast::AllOrDistinct::All => r::RecursiveSetOperationType::UnionAll,
            ast::AllOrDistinct::Distinct => r::RecursiveSetOperationType::UnionDistinct,
        };
        let mut seed_branches: Vec<Branch> = pipe_seed.into_iter().collect();
        for (index, input) in written_seeds.iter().enumerate() {
            let alias = format!("{producer}{}", index + 1);
            let (scan, namelist) = self.resolve_input(input, &alias)?;
            seed_branches.push(Branch { scan, namelist });
        }
        let seed_count = seed_branches.len();
        for branch in &seed_branches {
            self.recorded_column_access
                .extend(branch.namelist.iter().map(|column| column.column.id));
        }
        let first_seed_column_count = format_column_count(&seed_branches[0].namelist);
        let Matched {
            column_list,
            namelist,
            input_item_list: mut seed_items,
        } = match first.column_match {
            None => self.match_by_position(&written, seed_branches, op_type)?,
            Some(_) => self.match_by_name(&written, first, seed_branches, op_type)?,
        };
        let seed_types: Vec<Type> = column_list.iter().map(|column| column.ty.clone()).collect();
        let seed_collations: Vec<Collation> = column_list
            .iter()
            .map(|column| column.collation.clone())
            .collect();
        let non_recursive_term = if seed_items.len() == 1 {
            seed_items.pop().expect("one seed item")
        } else {
            self.union_of_seeds(seed_items, &column_list, first, op_type)
        };

        {
            let active = self
                .with_clauses
                .subqueries
                .last_mut()
                .expect("the recursive placeholder was just inserted");
            active.column_list.clone_from(&column_list);
            active.namelist.clone_from(&namelist);
            active.recursive = true;
            active.unavailable = false;
        }

        let recursive_span = written.branch_span(seed_count);
        let recursive_query_number = match &written.branches {
            WrittenBranches::EveryOneWritten(_) => seed_count + 1,
            WrittenBranches::ThePipeInputAndThen(..) => 1,
        };
        let recursive_alias = format!("{producer}{recursive_query_number}");
        let ref_info_start = self.with_clauses.recursive_refs.len();
        let (recursive_scan, recursive_namelist) = match &written.branches {
            WrittenBranches::EveryOneWritten(inputs) => self.resolve_input(
                inputs.last().expect("UNION has a final input"),
                &recursive_alias,
            )?,
            WrittenBranches::ThePipeInputAndThen(inputs, _) => {
                self.resolve_pipe_set_input(&inputs[0], &recursive_alias)?
            }
        };
        self.with_clauses
            .subqueries
            .last_mut()
            .expect("the active recursive entry remains registered")
            .recursive = false;

        validate_recursive_term(
            &recursive_scan,
            &self.with_clauses.recursive_refs[ref_info_start..],
            &unique_alias,
        )?;
        let recursive_branch = Branch {
            scan: recursive_scan,
            namelist: recursive_namelist,
        };
        if first.column_match.is_some() {
            let terms = WrittenSetOperation {
                recursive_term_at: Some(seed_count),
                ..written
            };
            let names = [
                BranchNames::new(&namelist),
                BranchNames::new(&recursive_branch.namelist),
            ];
            check_no_value_table(&terms, first, &names)?;
            final_column_names_from_branches(&terms, first, &names)?;
        } else if recursive_branch.namelist.len() != column_list.len() {
            return Err(mismatched_column_count(
                recursive_span,
                op_type,
                &written,
                (0, &first_seed_column_count),
                (seed_count, &format_column_count(&recursive_branch.namelist)),
            ));
        }
        reject_uncoercible_recursive_columns(
            &recursive_branch,
            &column_list,
            first
                .column_match
                .is_some()
                .then(|| BranchNames::new(&namelist)),
            recursive_span,
        )?;
        self.recorded_column_access
            .extend(recursive_branch.namelist.iter().map(|c| c.column.id));
        let recursive_term = if first.column_match.is_some() {
            let cast =
                self.cast_branch_by_name(recursive_branch, &column_list, seed_count, op_type)?;
            self.reorder_branch(cast, &column_list)
        } else {
            self.cast_branch(
                recursive_branch,
                &seed_types,
                &format!("{producer}{}_cast", seed_count + 1),
            )?
        };
        check_recursive_scan_collations(
            &written,
            recursive_span,
            &seed_collations,
            &recursive_term.output_column_list,
        )?;

        let recursive = r::Scan::Recursive(Box::new(r::RecursiveScan {
            hint_list,
            op_type: recursive_op_type,
            non_recursive_term: Box::new(non_recursive_term),
            recursive_term: Box::new(recursive_term),
            column_list,
        }));

        Ok((recursive, namelist))
    }
}

impl Analyzer<'_> {
    /// The UNION of a recursive query's non-recursive terms.
    fn union_of_seeds(
        &mut self,
        seed_items: Vec<r::SetOperationItem>,
        column_list: &[r::ResolvedColumn],
        first: &ast::SetOperationMetadata,
        op_type: r::SetOperationType,
    ) -> r::SetOperationItem {
        let producer = op_type.producer();
        let inner_columns: Vec<r::ResolvedColumn> = column_list
            .iter()
            .map(|column| {
                self.new_column_with_collation(
                    producer,
                    column.name.clone(),
                    column.ty.clone(),
                    column.collation.clone(),
                )
            })
            .collect();
        self.recorded_column_access
            .extend(inner_columns.iter().map(|column| column.id));
        r::SetOperationItem {
            scan: r::ScanSpine::new(r::Scan::SetOperation(r::SetOperationScan {
                hint_list: Vec::new(),
                op_type,
                column_match_mode: resolved_column_match_mode(first),
                column_propagation_mode: propagation_mode(first),
                input_item_list: seed_items,
                column_list: inner_columns.clone(),
            })),
            output_column_list: inner_columns,
        }
    }
}

/// The UNION a recursive query is written as, refusing every other shape.
fn recursive_union(query: &ast::Query) -> Result<WrittenSetOperation<'_>> {
    if let Some(order_by) = &query.order_by {
        return Err(Error::invalid_clause(
            Some(order_by.span),
            "A recursive query may not use ORDER BY",
        ));
    }
    if let Some(limit) = &query.limit_offset {
        return Err(Error::invalid_clause(
            Some(limit.span),
            "A recursive query may not use LIMIT",
        ));
    }
    let written = match query.pipe_operators.last() {
        Some(last) => {
            let ast::PipeOperatorKind::SetOperation { metadata, inputs } = &last.kind else {
                return Err(recursive_query_format_error(query.span));
            };
            WrittenSetOperation::pipe(metadata, inputs, last.span)
        }
        None => {
            let ast::QueryBody::SetOperation(op) = &query.body else {
                return Err(recursive_query_format_error(query.span));
            };
            WrittenSetOperation::standard(op)
        }
    };
    if written.first().op != ast::SetOpType::Union {
        return Err(recursive_query_format_error(query.span));
    }
    Ok(written)
}

/// Refuses a recursive-term column that does not coerce to its non-recursive
/// column, matched by name when `seed_names` is given and by position otherwise.
fn reject_uncoercible_recursive_columns(
    recursive_branch: &Branch,
    column_list: &[r::ResolvedColumn],
    seed_names: Option<BranchNames<'_>>,
    recursive_span: Span,
) -> Result<()> {
    let recursive_arguments = recursive_branch.producing_exprs();
    for (index, column) in recursive_branch.namelist.iter().enumerate() {
        let target = match &seed_names {
            Some(seed_names) => {
                &column_list[seed_names
                    .position(&column.name)
                    .expect("strict name matching established every recursive column")]
            }
            None => &column_list[index],
        };
        let argument = recursive_arguments.argument_of(&column.column);
        if !implicitly_coerces_to(&argument, &target.ty)? {
            let (source_name, target_name) = if seed_names.is_some() {
                (
                    crate::lexer::keyword::to_identifier_literal(&column.name),
                    crate::lexer::keyword::to_identifier_literal(&target.name),
                )
            } else {
                ((index + 1).to_string(), (index + 1).to_string())
            };
            return Err(Error::type_mismatch(
                Some(recursive_span),
                format!(
                    "Cannot coerce type ({}) of column {source_name} in the recursive term to type ({}) \
                     of column {target_name} in non-recursive term",
                    argument.ty(),
                    target.ty,
                ),
            ));
        }
    }
    Ok(())
}

fn check_recursive_scan_collations(
    written: &WrittenSetOperation<'_>,
    recursive_span: Span,
    non_recursive: &[Collation],
    recursive: &[r::ResolvedColumn],
) -> Result<()> {
    for (index, (seed, term)) in non_recursive.iter().zip(recursive).enumerate() {
        let mut merged = Collation::Unspecified;
        functions::merge_collation(&mut merged, seed)
            .expect("the first item merges into an empty annotation map without conflicting");
        if let Err((incoming, accumulated)) =
            functions::merge_collation(&mut merged, &term.collation)
        {
            return Err(Error::type_mismatch(
                Some(written.span),
                format!(
                    "Collation conflict: \"{}\" vs. \"{}\"; in column {}, item 2 of recursive scan",
                    functions::scalar_collation_name(&incoming),
                    functions::scalar_collation_name(&accumulated),
                    index + 1,
                ),
            ));
        }
    }
    for (index, (seed, term)) in non_recursive.iter().zip(recursive).enumerate() {
        if seed != &term.collation {
            return Err(Error::type_mismatch(
                Some(recursive_span),
                format!(
                    "Collation conflict: \"{}\" vs. \"{}\"; in column {} of recursive scan",
                    functions::annotation_map_debug(seed),
                    functions::annotation_map_debug(&term.collation),
                    index + 1,
                ),
            ));
        }
    }
    Ok(())
}

fn recursive_query_format_error(span: crate::Span) -> Error {
    Error::invalid_clause(
        Some(span),
        "Recursive query does not have the form <non-recursive-term> UNION \
         [ALL|DISTINCT] <recursive-term> or the pipe form <non-recursive-term> |> UNION \
         [ALL|DISTINCT] <recursive-term>",
    )
}

macro_rules! recursive_enclosures_in_refusal_priority {
    (
        $written_name:ident;
        $( $enclosure:ident => $refusal:expr, )+
    ) => {
        #[derive(Debug, Clone, Copy, PartialEq, Eq)]
        enum RecursiveEnclosure {
            $($enclosure,)+
        }

        impl RecursiveEnclosure {
            const IN_REFUSAL_PRIORITY: &'static [RecursiveEnclosure] =
                &[$(RecursiveEnclosure::$enclosure,)+];

            fn refusal(self, $written_name: &str) -> String {
                match self {
                    $(RecursiveEnclosure::$enclosure => $refusal,)+
                }
            }
        }
    };
}

recursive_enclosures_in_refusal_priority! {
    written_name;
    NestedWithEntry => format!(
        "Table '{written_name}' must not be recursively referenced from inside an inner \
         recursive query"
    ),
    SubqueryExpr => "A recursive reference from inside an expression subquery is not allowed"
        .to_string(),
    SetopDistinct => "A subquery containing a recursive reference must not use INTERSECT, UNION, \
                      or EXCEPT with the DISTINCT modifier"
        .to_string(),
    Sample => "A subquery containing a recursive reference must not use the TABLESAMPLE operator"
        .to_string(),
    OrderBy => "A subquery containing a recursive reference must not contain an ORDER BY clause"
        .to_string(),
    Limit => "A query containing a recursive reference must not use a LIMIT clause".to_string(),
    TvfArgument => "A query containing a recursive reference must not be used as an argument to \
                    a table-valued function"
        .to_string(),
    ExceptRhs => "A subquery containing a recursive reference must not be used as the right \
                  operand of EXCEPT"
        .to_string(),
}

#[derive(Debug, Clone, Copy, Default)]
struct RecursiveContext {
    entered: [bool; RecursiveEnclosure::IN_REFUSAL_PRIORITY.len()],
}

impl RecursiveContext {
    fn entering(self, what: RecursiveEnclosure) -> Self {
        self.entering_if(what, true)
    }

    fn entering_if(mut self, what: RecursiveEnclosure, enclosed: bool) -> Self {
        self.entered[what as usize] |= enclosed;
        self
    }

    fn first_violation(self) -> Option<RecursiveEnclosure> {
        RecursiveEnclosure::IN_REFUSAL_PRIORITY
            .iter()
            .copied()
            .find(|what| self.entered[*what as usize])
    }
}

fn validate_recursive_term(
    scan: &r::Scan,
    ref_info: &[RecursiveRefInfo],
    recursive_query_name: &str,
) -> Result<()> {
    use r::visit::Node;

    let mut seen_recursive_reference = false;
    let mut stack = vec![(Node::Scan(scan), RecursiveContext::default())];
    let mut children = Vec::new();
    while let Some((node, context)) = stack.pop() {
        match node {
            Node::Scan(r::Scan::RecursiveRef(reference)) => {
                let first_column_id = reference
                    .column_list
                    .first()
                    .expect("a recursive reference has at least one column")
                    .id;
                let info = ref_info
                    .iter()
                    .find(|info| info.first_column_id == first_column_id)
                    .expect("every RecursiveRefScan has analyzer source information");
                if !info
                    .recursive_query_name
                    .eq_ignore_ascii_case(recursive_query_name)
                {
                    return Err(Error::invalid_clause(
                        Some(info.span),
                        RecursiveEnclosure::NestedWithEntry.refusal(&info.written_name),
                    ));
                }
                if seen_recursive_reference {
                    return Err(Error::invalid_clause(
                        Some(info.span),
                        format!(
                            "Multiple recursive references to table '{}' are not allowed",
                            info.written_name
                        ),
                    ));
                }
                seen_recursive_reference = true;
                if let Some(what) = context.first_violation() {
                    return Err(Error::invalid_clause(
                        Some(info.span),
                        what.refusal(&info.written_name),
                    ));
                }
            }
            Node::Scan(r::Scan::Project(project)) => {
                stack.push((Node::Scan(&project.input), context));
                stack.extend(
                    project
                        .exprs
                        .iter()
                        .rev()
                        .map(|computed| (Node::ComputedColumn(computed), context)),
                );
            }
            Node::Scan(r::Scan::Recursive(recursive)) => {
                stack.push((
                    Node::SetOperationItem(&recursive.non_recursive_term),
                    context,
                ));
            }
            Node::WithEntry(entry) => {
                stack.push((
                    Node::Scan(&entry.subquery),
                    context.entering(RecursiveEnclosure::NestedWithEntry),
                ));
            }
            Node::Scan(r::Scan::SetOperation(set_op)) => {
                let distinct = matches!(
                    set_op.op_type,
                    r::SetOperationType::UnionDistinct
                        | r::SetOperationType::IntersectDistinct
                        | r::SetOperationType::ExceptDistinct
                );
                for (index, item) in set_op.input_item_list.iter().enumerate().rev() {
                    stack.push((
                        Node::SetOperationItem(item),
                        context
                            .entering_if(RecursiveEnclosure::SetopDistinct, distinct)
                            .entering_if(
                                RecursiveEnclosure::ExceptRhs,
                                set_op.op_type == r::SetOperationType::ExceptAll && index > 0,
                            ),
                    ));
                }
            }
            _ => {
                let context =
                    enclosure_entered_at(node).map_or(context, |what| context.entering(what));
                node.children(&mut children);
                stack.extend(children.drain(..).rev().map(|child| (child, context)));
            }
        }
    }
    Ok(())
}

fn enclosure_entered_at(node: r::visit::Node<'_>) -> Option<RecursiveEnclosure> {
    use r::visit::Node;

    match node {
        Node::Scan(r::Scan::Sample(_)) => Some(RecursiveEnclosure::Sample),
        Node::Scan(r::Scan::OrderBy(_)) => Some(RecursiveEnclosure::OrderBy),
        Node::Scan(r::Scan::LimitOffset(_)) => Some(RecursiveEnclosure::Limit),
        Node::Expr(r::Expr::SubqueryExpr(_)) => Some(RecursiveEnclosure::SubqueryExpr),
        Node::TvfArgument(_) => Some(RecursiveEnclosure::TvfArgument),
        _ => None,
    }
}

fn validate_match_by_name_for_recursive(metadata: &ast::SetOperationMetadata) -> Result<()> {
    use r::SetOperationColumnPropagationMode as P;
    let strict_without_list = matches!(
        metadata.column_match.as_ref().map(|m| m.mode),
        Some(ast::ColumnMatchMode::Corresponding | ast::ColumnMatchMode::ByName)
    ) && propagation_mode(metadata) == P::Strict;
    match metadata.column_match {
        None => Ok(()),
        Some(_) if strict_without_list => Ok(()),
        Some(_) if has_by_name(metadata) => Err(Error::invalid_clause(
            Some(metadata.span),
            "Only BY NAME is supported in recursive queries",
        )),
        Some(_) => Err(Error::invalid_clause(
            Some(metadata.span),
            "Only STRICT CORRESPONDING is supported in recursive queries",
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::{RecursiveContext, RecursiveEnclosure};

    #[test]
    fn every_enclosure_is_ranked_exactly_once() {
        let mut ranked = [0usize; RecursiveEnclosure::IN_REFUSAL_PRIORITY.len()];
        for what in RecursiveEnclosure::IN_REFUSAL_PRIORITY {
            ranked[*what as usize] += 1;
        }
        assert_eq!(
            ranked,
            [1; RecursiveEnclosure::IN_REFUSAL_PRIORITY.len()],
            "IN_REFUSAL_PRIORITY ranks every enclosure exactly once: a zero is an enclosure a \
             walk can enter but first_violation would never report, and a two is one rank \
             claimed by two enclosures",
        );
    }

    #[test]
    fn first_violation_answers_the_earliest_ranked_enclosure_a_walk_entered() {
        let ranks = RecursiveEnclosure::IN_REFUSAL_PRIORITY;
        for (rank, what) in ranks.iter().copied().enumerate() {
            assert_eq!(
                RecursiveContext::default().entering(what).first_violation(),
                Some(what),
                "{what:?} is reachable on its own",
            );
            assert_eq!(
                RecursiveContext::default()
                    .entering_if(what, false)
                    .first_violation(),
                None,
                "an enclosure the walk did not enter is no violation",
            );
            for later in ranks[rank + 1..].iter().copied() {
                assert_eq!(
                    RecursiveContext::default()
                        .entering(later)
                        .entering(what)
                        .first_violation(),
                    Some(what),
                    "{what:?} outranks {later:?} whichever order the walk entered them, because \
                     the answer is IN_REFUSAL_PRIORITY's order and never the walk's",
                );
            }
        }
    }
}
