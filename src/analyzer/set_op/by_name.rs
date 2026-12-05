use super::{
    Branch, BranchNames, CastBranch, Matched, ProducingExprs, WrittenSetOperation,
    by_name_on_string, has_by_name, merge_set_operation_collations, propagation_mode,
};
use crate::analyzer::types::{lit, set_operation_column_supertype};
use crate::analyzer::{Analyzer, NamedColumn, is_internal_alias};
use crate::ascii::CaseInsensitiveName;
use crate::ast;
use crate::error::{Error, Result};
use crate::resolved as r;
use crate::types::{Collation, Type};
use std::borrow::Cow;
use std::collections::HashSet;

impl Analyzer<'_> {
    pub(super) fn match_by_name(
        &mut self,
        written: &WrittenSetOperation<'_>,
        first: &ast::SetOperationMetadata,
        branches: Vec<Branch>,
        op_type: r::SetOperationType,
    ) -> Result<Matched> {
        let input_names: Vec<BranchNames<'_>> = branches
            .iter()
            .map(|branch| BranchNames::new(&branch.namelist))
            .collect();
        check_no_value_table(written, first, &input_names)?;
        let final_names = match &first.column_list {
            Some(list) => final_column_names_from_list(written, first, list, &input_names)?,
            None => final_column_names_from_branches(written, first, &input_names)?,
        };
        let supertypes =
            by_name_supertypes(written, &branches, &input_names, &final_names, op_type)?;
        let collations = set_operation_collations_by_name(written, &input_names, &final_names)?;

        let column_list: Vec<r::ResolvedColumn> = final_names
            .iter()
            .zip(&supertypes)
            .zip(collations)
            .map(|((name, ty), collation)| {
                self.new_column_with_collation(
                    op_type.producer(),
                    name.clone(),
                    ty.clone(),
                    collation,
                )
            })
            .collect();
        self.recorded_column_access
            .extend(column_list.iter().map(|c| c.id));
        let namelist: Vec<NamedColumn> = column_list
            .iter()
            .cloned()
            .map(|column| match input_names[0].get(&column.name) {
                Some(source) => {
                    let name = std::sync::Arc::clone(&column.name);
                    NamedColumn::as_explicit_as(source, name, column)
                }
                None => NamedColumn::implicit_of(column),
            })
            .collect();
        drop(input_names);

        let mut cast = Vec::with_capacity(branches.len());
        for (index, branch) in branches.into_iter().enumerate() {
            cast.push(self.cast_branch_by_name(branch, &column_list, index, op_type)?);
        }
        let mut input_item_list = Vec::with_capacity(cast.len());
        for branch in cast {
            input_item_list.push(self.reorder_branch(branch, &column_list));
        }
        Ok(Matched {
            column_list,
            namelist,
            input_item_list,
        })
    }

    pub(super) fn cast_branch_by_name(
        &mut self,
        branch: Branch,
        final_columns: &[r::ResolvedColumn],
        index: usize,
        op_type: r::SetOperationType,
    ) -> Result<CastBranch> {
        let final_positions =
            BranchNames::positions_of(final_columns.iter().map(|column| &*column.name));
        let mut final_of_branch: Vec<Option<usize>> = Vec::with_capacity(branch.namelist.len());
        let mut branch_of_final: Vec<Option<usize>> = vec![None; final_columns.len()];
        for (at, nc) in branch.namelist.iter().enumerate() {
            let matched = final_positions
                .get(&CaseInsensitiveName(&nc.name))
                .copied()
                .filter(|&i| branch_of_final[i].is_none());
            if let Some(i) = matched {
                branch_of_final[i] = Some(at);
            }
            final_of_branch.push(matched);
        }

        let targets: Vec<Type> = branch
            .namelist
            .iter()
            .zip(&final_of_branch)
            .map(|(nc, matched)| match matched {
                Some(i) => final_columns[*i].ty.clone(),
                None => nc.column.ty.clone(),
            })
            .collect();
        let alias = format!("{}{}_cast", op_type.producer(), index + 1);
        let r::SetOperationItem {
            scan,
            output_column_list: columns,
        } = self.cast_branch(branch, &targets, &alias)?;
        Ok(CastBranch {
            scan: scan.into_scan(),
            columns,
            branch_of_final,
        })
    }

    pub(super) fn reorder_branch(
        &mut self,
        branch: CastBranch,
        final_columns: &[r::ResolvedColumn],
    ) -> r::SetOperationItem {
        let CastBranch {
            scan,
            columns: branch_columns,
            branch_of_final,
        } = branch;
        let mut output_column_list = Vec::with_capacity(final_columns.len());
        let mut exprs = Vec::new();
        for (final_column, at) in final_columns.iter().zip(&branch_of_final) {
            let Some(at) = at else {
                let null = self.new_column(
                    NULL_PADDING_PRODUCER,
                    final_column.name.clone(),
                    final_column.ty.clone(),
                );
                self.recorded_column_access.insert(null.id);
                output_column_list.push(null.clone());
                exprs.push(r::ComputedColumn {
                    column: null,
                    expr: lit(r::Value::Null, final_column.ty.clone()),
                });
                continue;
            };
            output_column_list.push(branch_columns[*at].clone());
        }

        if output_column_list.as_slice() == scan.column_list() {
            debug_assert!(exprs.is_empty(), "a padded branch cannot already match");
            return r::SetOperationItem {
                scan: r::ScanSpine::new(scan),
                output_column_list,
            };
        }
        r::SetOperationItem {
            scan: r::ScanSpine::new(r::Scan::Project(r::ProjectScan {
                hint_list: Vec::new(),
                is_ordered: scan.is_ordered(),
                input: r::ScanSpine::new(scan),
                exprs,
                column_list: output_column_list.clone(),
                node_source: Some(r::NodeSource::SetOperationCorresponding),
            })),
            output_column_list,
        }
    }
}

fn set_operation_collations_by_name(
    written: &WrittenSetOperation<'_>,
    branches: &[BranchNames<'_>],
    names: &[std::sync::Arc<str>],
) -> Result<Vec<Collation>> {
    merge_set_operation_collations(
        written,
        names.len(),
        branches.iter().map(|branch| {
            names
                .iter()
                .map(|name| branch.get(name).map(|column| &column.column.collation))
        }),
    )
}

fn by_name_supertypes(
    written: &WrittenSetOperation<'_>,
    branches: &[Branch],
    branch_names: &[BranchNames<'_>],
    final_names: &[std::sync::Arc<str>],
    op_type: r::SetOperationType,
) -> Result<Vec<Type>> {
    let at = written.branch_span(1);
    let arguments: Vec<ProducingExprs<'_>> = branches.iter().map(Branch::producing_exprs).collect();
    let mut supertypes = Vec::with_capacity(final_names.len());
    for name in final_names {
        let owned: Vec<Cow<'_, r::Expr>> = arguments
            .iter()
            .zip(branch_names)
            .map(|(arguments, names)| match names.get(name) {
                Some(nc) => arguments.argument_of(&nc.column),
                None => Cow::Owned(lit(r::Value::Null, Type::Int64)),
            })
            .collect();
        let args: Vec<&r::Expr> = owned.iter().map(AsRef::as_ref).collect();
        supertypes.push(set_operation_column_supertype(&args, name, op_type, at)?);
    }
    Ok(supertypes)
}

const NULL_PADDING_PRODUCER: &str = "$null_column_for_outer_set_op";

fn by_name_string(metadata: &ast::SetOperationMetadata) -> &'static str {
    if has_by_name(metadata) {
        "BY NAME"
    } else {
        "CORRESPONDING"
    }
}

fn by_name_string_full(metadata: &ast::SetOperationMetadata) -> &'static str {
    use r::SetOperationColumnPropagationMode as P;
    match (has_by_name(metadata), propagation_mode(metadata)) {
        (true, P::Strict) => "BY NAME",
        (true, P::Inner) => "INNER BY NAME",
        (true, P::Left) => "LEFT BY NAME",
        (true, P::Full) => "FULL BY NAME",
        (false, P::Strict) => "STRICT CORRESPONDING",
        (false, P::Inner) => "CORRESPONDING",
        (false, P::Left) => "LEFT CORRESPONDING",
        (false, P::Full) => "FULL CORRESPONDING",
    }
}

fn column_names_to_string<'a>(names: impl IntoIterator<Item = &'a str>) -> String {
    let inner: Vec<String> = names
        .into_iter()
        .map(crate::lexer::keyword::to_identifier_literal)
        .collect();
    format!("[{}]", inner.join(", "))
}

pub(super) fn check_no_value_table(
    written: &WrittenSetOperation<'_>,
    first: &ast::SetOperationMetadata,
    branches: &[BranchNames<'_>],
) -> Result<()> {
    for (index, branch) in branches.iter().enumerate() {
        if branch.columns.iter().any(|nc| nc.is_value_table_column) {
            return Err(Error::invalid_clause(
                Some(first.op_span),
                format!(
                    "Value table type not allowed in set operations when {} is used: {}",
                    by_name_string(first),
                    written.query_label(index, false),
                ),
            ));
        }
    }
    Ok(())
}

pub(super) fn final_column_names_from_branches(
    written: &WrittenSetOperation<'_>,
    first: &ast::SetOperationMetadata,
    branches: &[BranchNames<'_>],
) -> Result<Vec<std::sync::Arc<str>>> {
    use r::SetOperationColumnPropagationMode as P;
    let by_name = by_name_string(first);

    for (index, branch) in branches.iter().enumerate() {
        let at = Some(written.branch_span(index));
        for (column_index, nc) in branch.columns.iter().enumerate() {
            if is_internal_alias(&nc.name) {
                return Err(Error::invalid_clause(
                    at,
                    format!(
                        "Anonymous columns are not allowed in set operations when {by_name} is \
                         used: {}, column {}",
                        written.query_label(index, false),
                        column_index + 1,
                    ),
                ));
            }
            if branch.repeats_an_earlier_name(column_index) {
                return Err(Error::duplicate_name(
                    at,
                    format!(
                        "Duplicate columns found when using {by_name} in set operations: {} in {}",
                        nc.name,
                        written.query_label(index, false),
                    ),
                ));
            }
        }
    }

    let first_names: Vec<std::sync::Arc<str>> = branches[0]
        .columns
        .iter()
        .map(|nc| nc.name.clone())
        .collect();
    match propagation_mode(first) {
        P::Inner => {
            let names: Vec<std::sync::Arc<str>> = first_names
                .into_iter()
                .filter(|name| branches.iter().skip(1).all(|b| b.has(name)))
                .collect();
            if names.is_empty() {
                return Err(Error::invalid_clause(
                    Some(first.op_span),
                    format!(
                        "Queries of the set operation using {by_name} do not have any columns in \
                         common"
                    ),
                ));
            }
            Ok(names)
        }
        P::Left => {
            for (index, branch) in branches.iter().enumerate().skip(1) {
                if !first_names.iter().any(|name| branch.has(name)) {
                    return Err(Error::invalid_clause(
                        Some(first.op_span),
                        format!(
                            "{} of the set operation with LEFT mode does not share any common \
                             columns with {}",
                            written.query_label(index, true),
                            written.query_label(0, false),
                        ),
                    ));
                }
            }
            Ok(first_names)
        }
        P::Full => {
            let mut names: Vec<std::sync::Arc<str>> = Vec::new();
            let mut seen: HashSet<CaseInsensitiveName<'_>> = HashSet::new();
            for branch in branches {
                for nc in branch.columns {
                    if seen.insert(CaseInsensitiveName(&nc.name)) {
                        names.push(nc.name.clone());
                    }
                }
            }
            Ok(names)
        }
        P::Strict => {
            for (index, branch) in branches.iter().enumerate().skip(1) {
                let same = branch.columns.len() == first_names.len()
                    && first_names.iter().all(|name| branch.has(name));
                if !same {
                    return Err(Error::invalid_clause(
                        Some(first.op_span),
                        format!(
                            "{} requires all input queries to have identical column names, but \
                             {} has {} and {} has {}",
                            by_name_string_full(first),
                            written.query_label(0, false),
                            column_names_to_string(first_names.iter().map(AsRef::as_ref)),
                            written.query_label(index, false),
                            column_names_to_string(
                                branch.columns.iter().map(|nc| nc.name.as_ref())
                            ),
                        ),
                    ));
                }
            }
            Ok(first_names)
        }
    }
}

fn final_column_names_from_list(
    written: &WrittenSetOperation<'_>,
    first: &ast::SetOperationMetadata,
    list: &ast::ColumnMatchList,
    branches: &[BranchNames<'_>],
) -> Result<Vec<std::sync::Arc<str>>> {
    use r::SetOperationColumnPropagationMode as P;
    let on = by_name_on_string(first);
    let by_or_on = if has_by_name(first) { "ON" } else { "BY" };

    let mut names: Vec<(std::sync::Arc<str>, crate::Span)> = Vec::with_capacity(list.columns.len());
    let mut listed: HashSet<CaseInsensitiveName<'_>> = HashSet::with_capacity(list.columns.len());
    for element in &list.columns {
        let ast::IdentifierOrUnpack::Identifier(identifier) = element else {
            return Err(Error::unsupported(
                "a `**` unpack in a CORRESPONDING BY / BY NAME ON list (an internal error \
                 upstream, and at the service)",
            ));
        };
        if !listed.insert(CaseInsensitiveName(&identifier.name)) {
            return Err(Error::duplicate_name(
                Some(identifier.span),
                format!(
                    "Duplicate identifiers are not allowed in the {on} list: {}",
                    identifier.name
                ),
            ));
        }
        names.push((identifier.name.as_str().into(), identifier.span));
    }

    for (index, branch) in branches.iter().enumerate() {
        for (column_index, nc) in branch.columns.iter().enumerate() {
            if !listed.contains(&CaseInsensitiveName(&nc.name)) {
                continue;
            }
            if branch.repeats_an_earlier_name(column_index) {
                return Err(Error::duplicate_name(
                    Some(written.branch_span(index)),
                    format!(
                        "The column name {} from the {on} list appears multiple times in {}",
                        nc.name,
                        written.query_label(index, false),
                    ),
                ));
            }
        }
    }

    let missing_in =
        |branch: &BranchNames<'_>| names.iter().find(|(name, _)| !branch.has(name)).cloned();
    match propagation_mode(first) {
        P::Inner => {
            for (index, branch) in branches.iter().enumerate() {
                if let Some((name, span)) = missing_in(branch) {
                    let by_name = by_name_string(first);
                    return Err(Error::name_not_found(
                        Some(span),
                        format!(
                            "The column name {name} from the {on} list does not appear in {}. All \
                             columns in the {by_or_on} list must appear in each input query unless \
                             FULL {by_name} or LEFT {by_name} is specified",
                            written.query_label(index, false),
                        ),
                    ));
                }
            }
        }
        P::Full => {
            for (name, span) in &names {
                if branches.iter().all(|b| !b.has(name)) {
                    return Err(Error::name_not_found(
                        Some(*span),
                        format!(
                            "The column name {name} from the {on} list does not appear in any \
                             input queries."
                        ),
                    ));
                }
            }
        }
        P::Left => {
            if let Some((name, span)) = missing_in(&branches[0]) {
                return Err(Error::name_not_found(
                    Some(span),
                    format!(
                        "The column name '{name}' from the LEFT {on} list must appear in {}",
                        written.query_label(0, false),
                    ),
                ));
            }
        }
        P::Strict => {
            for (index, branch) in branches.iter().enumerate() {
                let same = branch.columns.len() == names.len()
                    && names.iter().all(|(name, _)| branch.has(name));
                if !same {
                    return Err(Error::invalid_clause(
                        Some(written.branch_span(index)),
                        format!(
                            "{} must share the same set of column names as the {by_or_on} list \
                             when using {} {by_or_on}",
                            written.query_label(index, true),
                            by_name_string_full(first),
                        ),
                    ));
                }
            }
        }
    }

    Ok(names.into_iter().map(|(name, _)| name).collect())
}
