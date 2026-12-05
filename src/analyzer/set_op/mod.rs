mod by_name;
mod recursive;

use crate::analyzer::scope::NAME_INDEX_THRESHOLD;
use crate::analyzer::types::{
    add_cast_or_convert_literal, is_untyped_null, lit, set_operation_column_supertype,
};
use crate::analyzer::{Analyzer, NamedColumn, Scope, functions, project_scan};
use crate::ascii::CaseInsensitiveName;
use crate::ast;
use crate::error::{Error, Result, Span};
use crate::resolved as r;
use crate::types::{Collation, Type};
use std::borrow::Cow;
use std::collections::HashMap;

pub(super) struct WrittenSetOperation<'a> {
    metadata: &'a [ast::SetOperationMetadata],
    branches: WrittenBranches<'a>,
    span: Span,
    recursive_term_at: Option<usize>,
}

#[derive(Clone, Copy)]
enum WrittenBranches<'a> {
    EveryOneWritten(&'a [ast::QueryPrimary]),
    ThePipeInputAndThen(&'a [ast::PipeSetInput], Span),
}

impl<'a> WrittenSetOperation<'a> {
    fn standard(op: &'a ast::SetOperation) -> Self {
        WrittenSetOperation {
            metadata: &op.metadata,
            branches: WrittenBranches::EveryOneWritten(&op.inputs),
            span: op.span,
            recursive_term_at: None,
        }
    }

    fn pipe(
        metadata: &'a ast::SetOperationMetadata,
        arguments: &'a [ast::PipeSetInput],
        operator: Span,
    ) -> Self {
        WrittenSetOperation {
            metadata: std::slice::from_ref(metadata),
            branches: WrittenBranches::ThePipeInputAndThen(arguments, operator),
            span: operator,
            recursive_term_at: None,
        }
    }

    fn first(&self) -> &'a ast::SetOperationMetadata {
        self.metadata
            .first()
            .expect("a set operation has at least one operator")
    }

    fn written_index(&self, index: usize) -> usize {
        match self.recursive_term_at {
            Some(written) if index > 0 => written,
            _ => index,
        }
    }

    fn branch_span(&self, index: usize) -> Span {
        let index = self.written_index(index);
        match (&self.branches, index) {
            (WrittenBranches::EveryOneWritten(inputs), _) => input_location(&inputs[index]),
            (WrittenBranches::ThePipeInputAndThen(_, operator), 0) => *operator,
            (WrittenBranches::ThePipeInputAndThen(arguments, _), _) => {
                pipe_input_location(&arguments[index - 1])
            }
        }
    }

    fn query_label(&self, index: usize, capitalize: bool) -> String {
        let index = self.written_index(index);
        let label = match (&self.branches, index) {
            (WrittenBranches::EveryOneWritten(_), _) => format!("query {}", index + 1),
            (WrittenBranches::ThePipeInputAndThen(..), 0) => "pipe input table".to_string(),
            (WrittenBranches::ThePipeInputAndThen(..), _) => {
                format!("pipe argument query {index}")
            }
        };
        if !capitalize {
            return label;
        }
        let mut characters = label.chars();
        match characters.next() {
            None => label,
            Some(first) => format!("{}{}", first.to_ascii_uppercase(), characters.as_str()),
        }
    }
}

impl Analyzer<'_> {
    pub(super) fn resolve_set_operation(
        &mut self,
        op: &ast::SetOperation,
        order_by: Option<&ast::OrderBy>,
        limit_offset: Option<&ast::LimitOffset>,
    ) -> Result<(r::Scan, Vec<NamedColumn>)> {
        let written = WrittenSetOperation::standard(op);
        let (scan, namelist) = self.resolve_set_operation_scan(&written, op)?;
        let scope = super::pipe::input_scope(namelist).correlated_by(self.correlation.clone());
        let scan = self.resolve_query_order_by_and_limit(scan, &scope, order_by, limit_offset)?;
        reject_all_quantifier(&written)?;
        Ok((
            scan,
            std::rc::Rc::unwrap_or_clone(scope.columns).into_entries(),
        ))
    }

    pub(super) fn resolve_pipe_set_operation(
        &mut self,
        scan: r::Scan,
        scope: Scope,
        metadata: &ast::SetOperationMetadata,
        inputs: &[ast::PipeSetInput],
        operator: Span,
    ) -> Result<(r::Scan, Scope)> {
        let written = WrittenSetOperation::pipe(metadata, inputs, operator);
        validate_corresponding(metadata)?;
        let op_type = operation_type(metadata);
        let hint_list = self.resolve_hint(metadata.hint.as_ref())?;

        let namelist = scope.columns.entries().to_vec();
        self.recorded_column_access
            .extend(namelist.iter().map(|nc| nc.column.id));
        let mut branches: Vec<Branch> = Vec::with_capacity(inputs.len() + 1);
        branches.push(Branch { scan, namelist });
        for (index, input) in inputs.iter().enumerate() {
            let alias = format!("{}{}", op_type.producer(), index + 1);
            let (scan, namelist) = self.resolve_pipe_set_input(input, &alias)?;
            self.recorded_column_access
                .extend(namelist.iter().map(|nc| nc.column.id));
            branches.push(Branch { scan, namelist });
        }

        let (scan, namelist) = self.combine_branches(&written, branches, op_type, hint_list)?;
        reject_all_quantifier(&written)?;
        Ok((
            scan,
            super::pipe::input_scope(namelist).correlated_by(self.correlation.clone()),
        ))
    }

    fn resolve_pipe_set_input(
        &mut self,
        input: &ast::PipeSetInput,
        alias: &str,
    ) -> Result<(r::Scan, Vec<NamedColumn>)> {
        match input {
            ast::PipeSetInput::Query(query) => self.resolve_query(query, alias),
            ast::PipeSetInput::Table(table) => Err(refuse_table_statement(table)),
        }
    }

    fn resolve_set_operation_scan(
        &mut self,
        written: &WrittenSetOperation<'_>,
        op: &ast::SetOperation,
    ) -> Result<(r::Scan, Vec<NamedColumn>)> {
        let first = written.first();
        validate_hints(written)?;
        for metadata in &op.metadata {
            validate_corresponding(metadata)?;
        }
        validate_identical_operator(written, first)?;
        let op_type = operation_type(first);
        let hint_list = self.resolve_hint(first.hint.as_ref())?;

        let mut branches: Vec<Branch> = Vec::with_capacity(op.inputs.len());
        for (index, input) in op.inputs.iter().enumerate() {
            let alias = format!("{}{}", op_type.producer(), index + 1);
            let (scan, namelist) = self.resolve_input(input, &alias)?;
            self.recorded_column_access
                .extend(namelist.iter().map(|nc| nc.column.id));
            branches.push(Branch { scan, namelist });
        }
        self.combine_branches(written, branches, op_type, hint_list)
    }

    fn combine_branches(
        &mut self,
        written: &WrittenSetOperation<'_>,
        branches: Vec<Branch>,
        op_type: r::SetOperationType,
        hint_list: Vec<r::ResolvedOption>,
    ) -> Result<(r::Scan, Vec<NamedColumn>)> {
        let first = written.first();
        let Matched {
            column_list,
            namelist,
            input_item_list,
        } = match first.column_match {
            None => self.match_by_position(written, branches, op_type)?,
            Some(_) => self.match_by_name(written, first, branches, op_type)?,
        };

        debug_assert_eq!(
            input_item_list[0].output_column_list.len(),
            column_list.len(),
            "an item's output_column_list matches the scan's column_list 1:1"
        );

        Ok((
            r::Scan::SetOperation(r::SetOperationScan {
                hint_list,
                op_type,
                column_match_mode: resolved_column_match_mode(first),
                column_propagation_mode: propagation_mode(first),
                input_item_list,
                column_list,
            }),
            namelist,
        ))
    }

    fn match_by_position(
        &mut self,
        written: &WrittenSetOperation<'_>,
        branches: Vec<Branch>,
        op_type: r::SetOperationType,
    ) -> Result<Matched> {
        check_same_column_number(written, &branches, op_type)?;
        let supertypes = self.column_supertypes(written, &branches, op_type)?;
        let collations = set_operation_collations(written, &branches)?;

        let value_table = super::select::select_as::is_value_table(&branches[0].namelist);
        let namelist: Vec<NamedColumn> = branches[0]
            .namelist
            .iter()
            .zip(supertypes.iter().zip(collations))
            .map(|(nc, (ty, collation))| {
                let column = self.new_column_with_collation(
                    op_type.producer(),
                    nc.name.clone(),
                    ty.clone(),
                    collation,
                );
                if value_table {
                    NamedColumn::value_table_of(column)
                } else {
                    NamedColumn::as_explicit_as(nc, nc.name.clone(), column)
                }
            })
            .collect();
        let column_list: Vec<r::ResolvedColumn> =
            namelist.iter().map(|nc| nc.column.clone()).collect();
        self.recorded_column_access
            .extend(column_list.iter().map(|c| c.id));

        let mut input_item_list = Vec::with_capacity(branches.len());
        for (index, branch) in branches.into_iter().enumerate() {
            let alias = format!("{}{}_cast", op_type.producer(), index + 1);
            input_item_list.push(self.cast_branch(branch, &supertypes, &alias)?);
        }
        Ok(Matched {
            column_list,
            namelist,
            input_item_list,
        })
    }

    fn resolve_input(
        &mut self,
        input: &ast::QueryPrimary,
        alias: &str,
    ) -> Result<(r::Scan, Vec<NamedColumn>)> {
        match input {
            ast::QueryPrimary::Select(select) => {
                self.resolve_select(select, None, None, alias, false)
            }
            ast::QueryPrimary::Parenthesized(p) => self.resolve_query(&p.query, alias),
            ast::QueryPrimary::Table(table) => Err(refuse_table_statement(table)),
            ast::QueryPrimary::Aliased(aliased) => self
                .resolve_aliased_query_expression(aliased, None, None)
                .map(|(scan, scope)| {
                    (
                        scan,
                        std::rc::Rc::unwrap_or_clone(scope.columns).into_entries(),
                    )
                }),
        }
    }

    fn column_supertypes(
        &self,
        written: &WrittenSetOperation<'_>,
        branches: &[Branch],
        op_type: r::SetOperationType,
    ) -> Result<Vec<Type>> {
        let at = written.branch_span(1);
        let arguments: Vec<ProducingExprs<'_>> =
            branches.iter().map(Branch::producing_exprs).collect();
        let mut supertypes = Vec::with_capacity(branches[0].namelist.len());
        for i in 0..branches[0].namelist.len() {
            let owned: Vec<Cow<'_, r::Expr>> = branches
                .iter()
                .zip(&arguments)
                .map(|(branch, arguments)| arguments.argument_of(&branch.namelist[i].column))
                .collect();
            let args: Vec<&r::Expr> = owned.iter().map(AsRef::as_ref).collect();
            supertypes.push(set_operation_column_supertype(
                &args,
                &(i + 1).to_string(),
                op_type,
                at,
            )?);
        }
        Ok(supertypes)
    }

    fn cast_branch(
        &mut self,
        branch: Branch,
        supertypes: &[Type],
        alias: &str,
    ) -> Result<r::SetOperationItem> {
        let columns: Vec<r::ResolvedColumn> =
            branch.namelist.iter().map(|nc| nc.column.clone()).collect();
        if columns
            .iter()
            .zip(supertypes)
            .all(|(c, ty)| c.ty.equals(ty))
        {
            return Ok(r::SetOperationItem {
                scan: r::ScanSpine::new(branch.scan),
                output_column_list: columns,
            });
        }
        let mut output_column_list = Vec::with_capacity(columns.len());
        let mut exprs = Vec::with_capacity(columns.len());
        let arguments = branch.producing_exprs();
        for (column, target) in columns.iter().zip(supertypes) {
            if column.ty.equals(target) {
                output_column_list.push(column.clone());
                continue;
            }
            let argument = arguments.argument_of(column);
            let expr = if is_untyped_null(&argument) {
                lit(r::Value::Null, target.clone())
            } else if matches!(*argument, r::Expr::Literal { .. }) {
                add_cast_or_convert_literal(
                    argument.into_owned(),
                    target,
                    self.fold_env(),
                    self.literal_column_spans.get(column.id),
                )?
            } else {
                add_cast_or_convert_literal(
                    r::Expr::local_column_ref(column.clone()),
                    target,
                    self.fold_env(),
                    None,
                )?
            };
            let casted = self.new_column_with_collation(
                alias,
                column.name.clone(),
                target.clone(),
                column.collation.clone(),
            );
            self.recorded_column_access.insert(casted.id);
            output_column_list.push(casted.clone());
            exprs.push(r::ComputedColumn {
                column: casted,
                expr,
            });
        }
        drop(arguments);
        Ok(r::SetOperationItem {
            scan: r::ScanSpine::new(project_scan(branch.scan, exprs, output_column_list.clone())),
            output_column_list,
        })
    }
}

fn set_operation_collations(
    written: &WrittenSetOperation<'_>,
    branches: &[Branch],
) -> Result<Vec<Collation>> {
    merge_set_operation_collations(
        written,
        branches[0].namelist.len(),
        branches.iter().map(|branch| {
            branch
                .namelist
                .iter()
                .map(|column| Some(&column.column.collation))
        }),
    )
}

fn merge_set_operation_collations<'a>(
    written: &WrittenSetOperation<'_>,
    column_count: usize,
    inputs: impl Iterator<Item = impl Iterator<Item = Option<&'a Collation>>>,
) -> Result<Vec<Collation>> {
    let mut result = vec![Collation::Unspecified; column_count];
    for (item, columns) in inputs.enumerate() {
        for (index, (incoming, accumulated)) in columns.zip(&mut result).enumerate() {
            let Some(incoming) = incoming else { continue };
            if let Err((incoming_leaf, accumulated_leaf)) =
                functions::merge_collation(accumulated, incoming)
            {
                return Err(Error::type_mismatch(
                    Some(written.span),
                    format!(
                        "Collation conflict: \"{}\" vs. \"{}\"; in column {}, item {} of set \
                         operation scan",
                        functions::scalar_collation_name(&incoming_leaf),
                        functions::scalar_collation_name(&accumulated_leaf),
                        index + 1,
                        item + 1,
                    ),
                ));
            }
        }
    }
    Ok(result)
}

struct Branch {
    scan: r::Scan,
    namelist: Vec<NamedColumn>,
}

impl Branch {
    fn producing_exprs(&self) -> ProducingExprs<'_> {
        ProducingExprs::of(&self.scan)
    }
}

pub(super) enum ProducingExprs<'a> {
    Scanned(&'a [r::ComputedColumn]),
    Indexed(HashMap<usize, &'a r::Expr>),
}

impl<'a> ProducingExprs<'a> {
    pub(super) fn of(scan: &'a r::Scan) -> Self {
        let exprs = match scan {
            r::Scan::Project(project) => project.exprs.as_slice(),
            _ => &[],
        };
        if exprs.len() < NAME_INDEX_THRESHOLD {
            return Self::Scanned(exprs);
        }
        Self::Indexed(
            exprs
                .iter()
                .map(|computed| (computed.column.id, &computed.expr))
                .collect(),
        )
    }

    pub(super) fn argument_of(&self, column: &r::ResolvedColumn) -> Cow<'a, r::Expr> {
        let produced = match self {
            Self::Scanned(exprs) => exprs
                .iter()
                .find(|computed| computed.column.id == column.id)
                .map(|computed| &computed.expr),
            Self::Indexed(exprs) => exprs.get(&column.id).copied(),
        };
        match produced {
            Some(expr) => Cow::Borrowed(expr),
            None => Cow::Owned(r::Expr::local_column_ref(column.clone())),
        }
    }
}

struct CastBranch {
    scan: r::Scan,
    columns: Vec<r::ResolvedColumn>,
    branch_of_final: Vec<Option<usize>>,
}

struct Matched {
    column_list: Vec<r::ResolvedColumn>,
    namelist: Vec<NamedColumn>,
    input_item_list: Vec<r::SetOperationItem>,
}

struct BranchNames<'a> {
    columns: &'a [NamedColumn],
    first_by_name: HashMap<CaseInsensitiveName<'a>, usize>,
}

impl<'a> BranchNames<'a> {
    fn new(columns: &'a [NamedColumn]) -> Self {
        BranchNames {
            columns,
            first_by_name: Self::positions_of(columns.iter().map(|column| &*column.name)),
        }
    }

    fn positions_of(
        names: impl ExactSizeIterator<Item = &'a str>,
    ) -> HashMap<CaseInsensitiveName<'a>, usize> {
        let mut first_by_name = HashMap::with_capacity(names.len());
        for (index, name) in names.enumerate() {
            first_by_name
                .entry(CaseInsensitiveName(name))
                .or_insert(index);
        }
        first_by_name
    }

    fn position(&self, name: &str) -> Option<usize> {
        self.first_by_name.get(&CaseInsensitiveName(name)).copied()
    }

    fn get(&self, name: &str) -> Option<&'a NamedColumn> {
        self.position(name).map(|index| &self.columns[index])
    }

    fn has(&self, name: &str) -> bool {
        self.first_by_name.contains_key(&CaseInsensitiveName(name))
    }

    fn repeats_earlier_name(&self, index: usize) -> bool {
        self.position(&self.columns[index].name) != Some(index)
    }
}

fn has_by_name(metadata: &ast::SetOperationMetadata) -> bool {
    matches!(
        metadata.column_match.as_ref().map(|m| m.mode),
        Some(ast::ColumnMatchMode::ByName | ast::ColumnMatchMode::ByNameOn)
    )
}

fn by_name_on_string(metadata: &ast::SetOperationMetadata) -> &'static str {
    if has_by_name(metadata) {
        "BY NAME ON"
    } else {
        "CORRESPONDING BY"
    }
}

fn propagation_mode(metadata: &ast::SetOperationMetadata) -> r::SetOperationColumnPropagationMode {
    use r::SetOperationColumnPropagationMode as P;
    if let Some(written) = &metadata.column_propagation {
        return match written.mode {
            ast::ColumnPropagationMode::Strict => P::Strict,
            ast::ColumnPropagationMode::Inner => P::Inner,
            ast::ColumnPropagationMode::Left => P::Left,
            ast::ColumnPropagationMode::Full => P::Full,
        };
    }
    match metadata.column_match {
        None => P::Strict,
        Some(_) if has_by_name(metadata) => P::Strict,
        Some(_) => P::Inner,
    }
}

fn resolved_column_match_mode(
    metadata: &ast::SetOperationMetadata,
) -> r::SetOperationColumnMatchMode {
    match metadata.column_match.as_ref().map(|m| m.mode) {
        None => r::SetOperationColumnMatchMode::ByPosition,
        Some(ast::ColumnMatchMode::Corresponding | ast::ColumnMatchMode::ByName) => {
            r::SetOperationColumnMatchMode::Corresponding
        }
        Some(ast::ColumnMatchMode::CorrespondingBy | ast::ColumnMatchMode::ByNameOn) => {
            r::SetOperationColumnMatchMode::CorrespondingBy
        }
    }
}

fn validate_hints(written: &WrittenSetOperation<'_>) -> Result<()> {
    for metadata in written.metadata.iter().skip(1) {
        if let Some(hint) = &metadata.hint {
            return Err(Error::invalid_clause(
                Some(hint.span),
                "Syntax error: Hints on set operations must appear on the first  operation.",
            ));
        }
    }
    Ok(())
}

fn validate_corresponding(metadata: &ast::SetOperationMetadata) -> Result<()> {
    if metadata.column_match.is_none()
        && let Some(propagation) = &metadata.column_propagation
    {
        return Err(Error::invalid_clause(
            Some(propagation.span),
            format!(
                "{} in set operations cannot be used without CORRESPONDING",
                propagation_mode_name(propagation_mode(metadata), false),
            ),
        ));
    }
    Ok(())
}

fn propagation_mode_name(
    mode: r::SetOperationColumnPropagationMode,
    for_by_name: bool,
) -> &'static str {
    use r::SetOperationColumnPropagationMode as P;
    match mode {
        P::Full => "FULL",
        P::Left => "LEFT",
        P::Inner => "INNER",
        P::Strict if for_by_name => "none",
        P::Strict => "STRICT",
    }
}

fn validate_identical_operator(
    written: &WrittenSetOperation<'_>,
    first: &ast::SetOperationMetadata,
) -> Result<()> {
    for metadata in written.metadata.iter().skip(1) {
        if metadata.op != first.op || metadata.all_or_distinct != first.all_or_distinct {
            return Err(Error::invalid_clause(
                Some(metadata.op_span),
                "Syntax error: Different set operations cannot be used in the same query without \
                 using parentheses for grouping",
            ));
        }
        let match_mode = metadata.column_match.as_ref().map(|m| m.mode);
        if match_mode != first.column_match.as_ref().map(|m| m.mode) {
            let at = metadata
                .column_match
                .as_ref()
                .or(first.column_match.as_ref());
            return Err(Error::invalid_clause(
                at.map(|m| m.span),
                "Different set operation modifiers cannot be used in the same query without using \
                 parentheses for grouping",
            ));
        }
        if propagation_mode(metadata) != propagation_mode(first) {
            let at = metadata
                .column_propagation
                .as_ref()
                .or(first.column_propagation.as_ref());
            return Err(Error::invalid_clause(
                at.map(|p| p.span),
                format!(
                    "Different set operation modifiers ({} and {}) cannot be used in the same \
                     query without using parentheses for grouping",
                    propagation_mode_name(propagation_mode(first), has_by_name(first)),
                    propagation_mode_name(propagation_mode(metadata), has_by_name(metadata)),
                ),
            ));
        }
        if !same_by_list(metadata, first) {
            return Err(Error::invalid_clause(
                metadata.column_list.as_ref().map(|l| l.span),
                format!(
                    "Different {} lists cannot be used in the same query without using parentheses \
                     for grouping",
                    by_name_on_string(first),
                ),
            ));
        }
    }
    Ok(())
}

fn same_by_list(a: &ast::SetOperationMetadata, b: &ast::SetOperationMetadata) -> bool {
    fn names(metadata: &ast::SetOperationMetadata) -> &[ast::IdentifierOrUnpack] {
        metadata.column_list.as_ref().map_or(&[], |l| &l.columns)
    }
    let (a, b) = (names(a), names(b));
    a.len() == b.len()
        && a.iter().zip(b).all(|(a, b)| match (a, b) {
            (ast::IdentifierOrUnpack::Identifier(a), ast::IdentifierOrUnpack::Identifier(b)) => {
                a.name.eq_ignore_ascii_case(&b.name)
            }
            _ => false,
        })
}

pub(super) fn operation_type(metadata: &ast::SetOperationMetadata) -> r::SetOperationType {
    let distinct = metadata.all_or_distinct == ast::AllOrDistinct::Distinct;
    match (metadata.op, distinct) {
        (ast::SetOpType::Union, false) => r::SetOperationType::UnionAll,
        (ast::SetOpType::Union, true) => r::SetOperationType::UnionDistinct,
        (ast::SetOpType::Intersect, false) => r::SetOperationType::IntersectAll,
        (ast::SetOpType::Intersect, true) => r::SetOperationType::IntersectDistinct,
        (ast::SetOpType::Except, false) => r::SetOperationType::ExceptAll,
        (ast::SetOpType::Except, true) => r::SetOperationType::ExceptDistinct,
    }
}

fn reject_all_quantifier(written: &WrittenSetOperation<'_>) -> Result<()> {
    let first = written.first();
    if first.all_or_distinct != ast::AllOrDistinct::All {
        return Ok(());
    }
    let (all, distinct) = match first.op {
        ast::SetOpType::Except => ("EXCEPT ALL", "EXCEPT DISTINCT"),
        ast::SetOpType::Intersect => ("INTERSECT ALL", "INTERSECT DISTINCT"),
        ast::SetOpType::Union => return Ok(()),
    };
    Err(Error::feature_not_enabled(
        None,
        format!("{all} is not supported. Only {distinct} is supported."),
    ))
}

fn mismatched_column_count(
    at: Span,
    op_type: r::SetOperationType,
    written: &WrittenSetOperation<'_>,
    first: (usize, &str),
    second: (usize, &str),
) -> Error {
    Error::invalid_clause(
        Some(at),
        format!(
            "Queries in {} have mismatched column count; {}{}, {}{}",
            op_type.sql(),
            written.query_label(first.0, false),
            first.1,
            written.query_label(second.0, false),
            second.1,
        ),
    )
}

fn check_same_column_number(
    written: &WrittenSetOperation<'_>,
    branches: &[Branch],
    op_type: r::SetOperationType,
) -> Result<()> {
    let first = branches[0].namelist.len();
    for (index, branch) in branches.iter().enumerate().skip(1) {
        if branch.namelist.len() != first {
            return Err(mismatched_column_count(
                written.branch_span(index),
                op_type,
                written,
                (0, &format_column_count(&branches[0].namelist)),
                (index, &format_column_count(&branch.namelist)),
            ));
        }
    }
    Ok(())
}

fn format_column_count(namelist: &[NamedColumn]) -> String {
    if super::select::select_as::is_value_table(namelist) {
        return " is value table with 1 column".to_string();
    }
    match namelist.len() {
        1 => " has 1 column".to_string(),
        count => format!(" has {count} columns"),
    }
}

fn input_location(input: &ast::QueryPrimary) -> crate::Span {
    match input {
        ast::QueryPrimary::Parenthesized(p) => p.query.span,
        other => other.span(),
    }
}

pub(super) fn refuse_table_statement(table: &ast::TableClause) -> Error {
    Error::feature_not_enabled(Some(table.span), "TABLE statements are not supported")
}

fn pipe_input_location(input: &ast::PipeSetInput) -> crate::Span {
    match input {
        ast::PipeSetInput::Query(query) => query.span,
        ast::PipeSetInput::Table(table) => table.span,
    }
}

impl r::SetOperationType {
    fn producer(self) -> &'static str {
        match self {
            r::SetOperationType::UnionAll => "$union_all",
            r::SetOperationType::UnionDistinct => "$union_distinct",
            r::SetOperationType::IntersectAll => "$intersect_all",
            r::SetOperationType::IntersectDistinct => "$intersect_distinct",
            r::SetOperationType::ExceptAll => "$except_all",
            r::SetOperationType::ExceptDistinct => "$except_distinct",
        }
    }

    pub(super) fn sql(self) -> &'static str {
        match self {
            r::SetOperationType::UnionAll => "UNION ALL",
            r::SetOperationType::UnionDistinct => "UNION DISTINCT",
            r::SetOperationType::IntersectAll => "INTERSECT ALL",
            r::SetOperationType::IntersectDistinct => "INTERSECT DISTINCT",
            r::SetOperationType::ExceptAll => "EXCEPT ALL",
            r::SetOperationType::ExceptDistinct => "EXCEPT DISTINCT",
        }
    }
}
