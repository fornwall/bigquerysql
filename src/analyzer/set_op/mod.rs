use crate::ascii::EqIgnoreCase as _;
mod by_name;
mod recursive;

use crate::analyzer::select::star::listed_identifier;
use crate::analyzer::types::{
    add_cast_or_convert_literal, is_untyped_null, lit, set_operation_column_supertype,
};
use crate::analyzer::{Analyzer, NamedColumn, Scope, functions, project_scan};
use crate::ast;
use crate::error::{Error, Result, Span};
use crate::hash::FastMap;
use crate::resolved as r;
use crate::types::{Collation, Type};
use std::borrow::Cow;

/// A set operation in standard or pipe syntax.
struct SetOperationSyntax<'a> {
    metadata: &'a [ast::SetOperationMetadata],
    inputs: Inputs<'a>,
    span: Span,
}

#[derive(Clone, Copy)]
enum Inputs<'a> {
    Standard(&'a [ast::QueryPrimary]),
    /// The arguments of the pipe operator; its input table is the branch before them.
    Pipe(&'a [ast::PipeSetInput]),
}

impl Inputs<'_> {
    fn len(self) -> usize {
        match self {
            Inputs::Standard(inputs) => inputs.len(),
            Inputs::Pipe(arguments) => arguments.len(),
        }
    }
}

impl<'a> SetOperationSyntax<'a> {
    fn standard(op: &'a ast::SetOperation) -> Self {
        SetOperationSyntax {
            metadata: &op.metadata,
            inputs: Inputs::Standard(&op.inputs),
            span: op.span,
        }
    }

    fn pipe(
        metadata: &'a ast::SetOperationMetadata,
        arguments: &'a [ast::PipeSetInput],
        span: Span,
    ) -> Self {
        SetOperationSyntax {
            metadata: std::slice::from_ref(metadata),
            inputs: Inputs::Pipe(arguments),
            span,
        }
    }

    fn first(&self) -> &'a ast::SetOperationMetadata {
        self.metadata
            .first()
            .expect("a set operation has at least one operator")
    }

    fn branch_span(&self, index: usize) -> Span {
        match (self.inputs, index) {
            (Inputs::Standard(inputs), _) => match &inputs[index] {
                ast::QueryPrimary::Parenthesized(p) => p.query.span,
                other => other.span(),
            },
            (Inputs::Pipe(_), 0) => self.span,
            (Inputs::Pipe(arguments), _) => pipe_input_span(&arguments[index - 1]),
        }
    }

    fn branch_label(&self, index: usize) -> String {
        match (self.inputs, index) {
            (Inputs::Standard(_), _) => format!("query {}", index + 1),
            (Inputs::Pipe(_), 0) => "pipe input table".to_string(),
            (Inputs::Pipe(_), _) => format!("pipe argument query {index}"),
        }
    }

    fn capitalized_branch_label(&self, index: usize) -> String {
        let mut label = self.branch_label(index);
        label[..1].make_ascii_uppercase();
        label
    }
}

pub(super) struct Branch {
    pub(super) scan: r::Scan,
    pub(super) namelist: Vec<NamedColumn>,
    /// The position in `namelist` of each column of the set operation, or `None` where this
    /// branch pads it with NULL. Unset, the columns match by position.
    pub(super) positions: Option<Vec<Option<usize>>>,
}

impl Branch {
    fn new((scan, namelist): (r::Scan, Vec<NamedColumn>)) -> Self {
        Branch {
            scan,
            namelist,
            positions: None,
        }
    }

    fn position(&self, index: usize) -> Option<usize> {
        self.positions
            .as_ref()
            .map_or(Some(index), |positions| positions[index])
    }

    fn column(&self, index: usize) -> Option<&NamedColumn> {
        self.position(index).map(|at| &self.namelist[at])
    }
}

struct CastBranch {
    scan: r::Scan,
    columns: Vec<r::ResolvedColumn>,
    positions: Option<Vec<Option<usize>>>,
}

struct CombinedBranches {
    items: Vec<r::SetOperationItem>,
    column_list: Vec<r::ResolvedColumn>,
    namelist: Vec<NamedColumn>,
}

impl Analyzer<'_> {
    pub(super) fn resolve_set_operation(
        &mut self,
        op: &ast::SetOperation,
        order_by: Option<&ast::OrderBy>,
        limit_offset: Option<&ast::LimitOffset>,
    ) -> Result<(r::Scan, Vec<NamedColumn>)> {
        let (scan, scope) =
            self.resolve_set_operation_scan(&SetOperationSyntax::standard(op), None)?;
        let scan = self.resolve_query_order_by_and_limit(scan, &scope, order_by, limit_offset)?;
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
        arguments: &[ast::PipeSetInput],
        operator: Span,
    ) -> Result<(r::Scan, Scope)> {
        self.resolve_set_operation_scan(
            &SetOperationSyntax::pipe(metadata, arguments, operator),
            Some(Branch::new((scan, scope.columns.entries().to_vec()))),
        )
    }

    fn resolve_set_operation_scan(
        &mut self,
        syntax: &SetOperationSyntax<'_>,
        pipe_input: Option<Branch>,
    ) -> Result<(r::Scan, Scope)> {
        validate_operators(syntax, false)?;
        let op_type = operation_type(syntax.first());
        let hint_list = self.resolve_hint(syntax.first().hint.as_ref())?;
        let mut branches = Vec::with_capacity(syntax.inputs.len() + 1);
        branches.extend(pipe_input);
        for index in 0..syntax.inputs.len() {
            branches.push(self.resolve_set_operation_input(syntax.inputs, index, op_type)?);
        }
        let combined = self.combine_branches(syntax, branches, op_type)?;
        let scan = set_operation_scan(
            syntax,
            op_type,
            hint_list,
            combined.items,
            combined.column_list,
        );
        let scope = super::pipe::input_scope(combined.namelist);
        Ok((scan, scope.correlated_by(self.correlation.clone())))
    }

    fn resolve_set_operation_input(
        &mut self,
        inputs: Inputs<'_>,
        index: usize,
        op_type: r::SetOperationType,
    ) -> Result<Branch> {
        let alias = format!("{}{}", op_type.producer(), index + 1);
        let resolved = match inputs {
            Inputs::Standard(inputs) => match &inputs[index] {
                ast::QueryPrimary::Select(select) => {
                    self.resolve_select(select, None, None, &alias, false)
                }
                ast::QueryPrimary::Parenthesized(p) => self.resolve_query(&p.query, &alias),
                ast::QueryPrimary::Table(table) => Err(table_statement_error(table)),
                ast::QueryPrimary::Aliased(aliased) => self
                    .resolve_aliased_query_expression(aliased, None, None)
                    .map(|(scan, scope)| {
                        (
                            scan,
                            std::rc::Rc::unwrap_or_clone(scope.columns).into_entries(),
                        )
                    }),
            },
            Inputs::Pipe(arguments) => match &arguments[index] {
                ast::PipeSetInput::Query(query) => self.resolve_query(query, &alias),
                ast::PipeSetInput::Table(table) => Err(table_statement_error(table)),
            },
        };
        resolved.map(Branch::new)
    }

    /// Matches the branches' columns and casts each branch to the types they share.
    fn combine_branches(
        &mut self,
        syntax: &SetOperationSyntax<'_>,
        mut branches: Vec<Branch>,
        op_type: r::SetOperationType,
    ) -> Result<CombinedBranches> {
        for branch in &branches {
            self.recorded_column_access
                .extend(branch.namelist.iter().map(|nc| nc.column.id));
        }
        let by_name = syntax.first().column_match.is_some();
        let names = if by_name {
            by_name::match_branches(syntax, &mut branches)?
        } else {
            check_same_column_number(syntax, &branches, op_type)?;
            branches[0]
                .namelist
                .iter()
                .map(|nc| nc.name.clone())
                .collect()
        };
        let supertypes = column_supertypes(
            &branches,
            names.iter().enumerate().map(|(index, name)| {
                if by_name {
                    Cow::Borrowed(&**name)
                } else {
                    Cow::Owned((index + 1).to_string())
                }
            }),
            op_type,
            syntax.branch_span(1),
        )?;
        let collations = merge_collations(syntax, &branches, names.len())?;

        let value_table = super::select::select_as::is_value_table(&branches[0].namelist);
        let namelist: Vec<NamedColumn> = names
            .into_iter()
            .zip(supertypes.into_iter().zip(collations))
            .enumerate()
            .map(|(index, (name, (ty, collation)))| {
                let column =
                    self.new_column_with_collation(op_type.producer(), name.clone(), ty, collation);
                match branches[0].column(index) {
                    None => NamedColumn::implicit_of(column),
                    Some(_) if value_table => NamedColumn::value_table_of(column),
                    Some(source) => NamedColumn::as_explicit_as(source, name, column),
                }
            })
            .collect();
        let column_list: Vec<r::ResolvedColumn> =
            namelist.iter().map(|nc| nc.column.clone()).collect();
        self.recorded_column_access
            .extend(column_list.iter().map(|c| c.id));

        let cast = branches
            .into_iter()
            .enumerate()
            .map(|(index, branch)| {
                let producer = format!("{}{}_cast", op_type.producer(), index + 1);
                self.cast_branch(branch, &column_list, &producer)
            })
            .collect::<Result<Vec<_>>>()?;
        let items = cast
            .into_iter()
            .map(|item| self.finish_item(item, &column_list))
            .collect();
        Ok(CombinedBranches {
            items,
            column_list,
            namelist,
        })
    }

    /// Casts the columns `branch` gives the set operation to the types of `column_list`, keeping
    /// the others.
    fn cast_branch(
        &mut self,
        branch: Branch,
        column_list: &[r::ResolvedColumn],
        producer: &str,
    ) -> Result<CastBranch> {
        let mut targets: Vec<&Type> = branch.namelist.iter().map(|nc| &nc.column.ty).collect();
        for (index, column) in column_list.iter().enumerate() {
            if let Some(at) = branch.position(index) {
                targets[at] = &column.ty;
            }
        }
        let (exprs, columns) =
            self.cast_columns(&branch.scan, &branch.namelist, &targets, producer)?;
        Ok(CastBranch {
            scan: if exprs.is_empty() {
                branch.scan
            } else {
                project_scan(branch.scan, exprs, columns.clone())
            },
            columns,
            positions: branch.positions,
        })
    }

    /// Pads and reorders the columns of a branch that matches by name.
    fn finish_item(
        &mut self,
        branch: CastBranch,
        column_list: &[r::ResolvedColumn],
    ) -> r::SetOperationItem {
        let CastBranch {
            scan,
            columns,
            positions,
        } = branch;
        let Some(positions) = positions else {
            return r::SetOperationItem {
                scan: r::ScanSpine::new(scan),
                output_column_list: columns,
            };
        };
        let mut exprs = Vec::new();
        let output_column_list: Vec<r::ResolvedColumn> = column_list
            .iter()
            .zip(positions)
            .map(|(column, at)| {
                if let Some(at) = at {
                    return columns[at].clone();
                }
                let null = self.new_column(
                    "$null_column_for_outer_set_op",
                    column.name.clone(),
                    column.ty.clone(),
                );
                self.recorded_column_access.insert(null.id);
                exprs.push(r::ComputedColumn {
                    column: null.clone(),
                    expr: lit(r::Value::Null, column.ty.clone()),
                });
                null
            })
            .collect();
        let scan = if output_column_list == scan.column_list() {
            debug_assert!(exprs.is_empty(), "a padded branch cannot already match");
            scan
        } else {
            r::Scan::Project(r::ProjectScan {
                hint_list: Vec::new(),
                is_ordered: scan.is_ordered(),
                input: r::ScanSpine::new(scan),
                exprs,
                column_list: output_column_list.clone(),
                node_source: Some(r::NodeSource::SetOperationCorresponding),
            })
        };
        r::SetOperationItem {
            scan: r::ScanSpine::new(scan),
            output_column_list,
        }
    }

    /// Computes a cast for each of a branch's columns that is not of its target type, returning
    /// the casts and the columns that then hold the branch's values.
    pub(super) fn cast_columns(
        &mut self,
        scan: &r::Scan,
        namelist: &[NamedColumn],
        targets: &[&Type],
        producer: &str,
    ) -> Result<(Vec<r::ComputedColumn>, Vec<r::ResolvedColumn>)> {
        let mut columns: Vec<_> = namelist.iter().map(|nc| nc.column.clone()).collect();
        let mut casts = Vec::new();
        let mut computed = None;
        for (column, target) in columns.iter_mut().zip(targets) {
            if column.ty.equals(target) {
                continue;
            }
            let value = value_of(computed.get_or_insert_with(|| computed_exprs(scan)), column);
            let expr = if is_untyped_null(&value) {
                lit(r::Value::Null, (*target).clone())
            } else {
                let (source, literal_at) = if matches!(*value, r::Expr::Literal { .. }) {
                    (
                        value.into_owned(),
                        self.literal_column_spans.get(&column.id).copied(),
                    )
                } else {
                    (r::Expr::local_column_ref(column.clone()), None)
                };
                add_cast_or_convert_literal(source, target, self.fold_env(), literal_at)?
            };
            let cast = self.new_column_with_collation(
                producer,
                column.name.clone(),
                (*target).clone(),
                column.collation.clone(),
            );
            self.recorded_column_access.insert(cast.id);
            casts.push(r::ComputedColumn {
                column: cast.clone(),
                expr,
            });
            *column = cast;
        }
        Ok((casts, columns))
    }
}

fn set_operation_scan(
    syntax: &SetOperationSyntax<'_>,
    op_type: r::SetOperationType,
    hint_list: Vec<r::ResolvedOption>,
    input_item_list: Vec<r::SetOperationItem>,
    column_list: Vec<r::ResolvedColumn>,
) -> r::Scan {
    use r::SetOperationColumnMatchMode as Match;
    r::Scan::SetOperation(r::SetOperationScan {
        hint_list,
        op_type,
        column_match_mode: match syntax.first().column_match.as_ref().map(|m| m.mode) {
            None => Match::ByPosition,
            Some(ast::ColumnMatchMode::Corresponding | ast::ColumnMatchMode::ByName) => {
                Match::Corresponding
            }
            Some(ast::ColumnMatchMode::CorrespondingBy | ast::ColumnMatchMode::ByNameOn) => {
                Match::CorrespondingBy
            }
        },
        column_propagation_mode: propagation_mode(syntax.first()),
        input_item_list,
        column_list,
    })
}

/// The type each column of a set operation has: the supertype of what the branches compute for
/// it, so that a literal coerces as one. `labels` name the columns in errors.
pub(super) fn column_supertypes(
    branches: &[Branch],
    labels: impl Iterator<Item = impl AsRef<str>>,
    op_type: r::SetOperationType,
    at: Span,
) -> Result<Vec<Type>> {
    let computed: Vec<_> = branches.iter().map(|b| computed_exprs(&b.scan)).collect();
    let mut supertypes = Vec::with_capacity(labels.size_hint().0);
    for (index, label) in labels.enumerate() {
        let values: Vec<Cow<'_, r::Expr>> = branches
            .iter()
            .zip(&computed)
            .map(|(branch, computed)| match branch.column(index) {
                Some(named) => value_of(computed, &named.column),
                None => Cow::Owned(lit(r::Value::Null, Type::Int64)),
            })
            .collect();
        let values: Vec<&r::Expr> = values.iter().map(AsRef::as_ref).collect();
        supertypes.push(set_operation_column_supertype(
            &values,
            label.as_ref(),
            op_type,
            at,
        )?);
    }
    Ok(supertypes)
}

/// The expressions the last projection of `scan` computes, by column id.
fn computed_exprs(scan: &r::Scan) -> FastMap<usize, &r::Expr> {
    match scan {
        r::Scan::Project(project) => project
            .exprs
            .iter()
            .map(|computed| (computed.column.id, &computed.expr))
            .collect(),
        r::Scan::GraphLinear(linear) => linear.scan_list.last().map_or_default(computed_exprs),
        _ => FastMap::default(),
    }
}

fn value_of<'a>(
    computed: &FastMap<usize, &'a r::Expr>,
    column: &r::ResolvedColumn,
) -> Cow<'a, r::Expr> {
    match computed.get(&column.id) {
        Some(expr) => Cow::Borrowed(expr),
        None => Cow::Owned(r::Expr::local_column_ref(column.clone())),
    }
}

fn merge_collations(
    syntax: &SetOperationSyntax<'_>,
    branches: &[Branch],
    column_count: usize,
) -> Result<Vec<Collation>> {
    let mut merged = vec![Collation::Unspecified; column_count];
    for (item, branch) in branches.iter().enumerate() {
        for (index, accumulated) in merged.iter_mut().enumerate() {
            let Some(named) = branch.column(index) else {
                continue;
            };
            functions::merge_collation(accumulated, &named.column.collation).map_err(
                |(incoming, accumulated)| {
                    Error::type_mismatch(
                        Some(syntax.span),
                        format!(
                            "Collation conflict: \"{}\" vs. \"{}\"; in column {}, item {} of set \
                             operation scan",
                            functions::scalar_collation_name(&incoming),
                            functions::scalar_collation_name(&accumulated),
                            index + 1,
                            item + 1,
                        ),
                    )
                },
            )?;
        }
    }
    Ok(merged)
}

fn is_by_name(metadata: &ast::SetOperationMetadata) -> bool {
    matches!(
        metadata.column_match.as_ref().map(|m| m.mode),
        Some(ast::ColumnMatchMode::ByName | ast::ColumnMatchMode::ByNameOn)
    )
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
    if metadata.column_match.is_none() || is_by_name(metadata) {
        P::Strict
    } else {
        P::Inner
    }
}

/// Validates the operators; `recursive` is set for the UNION of a recursive query, which matches
/// columns by name only under the strict modes.
fn validate_operators(syntax: &SetOperationSyntax<'_>, recursive: bool) -> Result<()> {
    if let Some(hint) = syntax.metadata[1..].iter().find_map(|m| m.hint.as_ref()) {
        return Err(Error::invalid_clause(
            Some(hint.span),
            "Syntax error: Hints on set operations must appear on the first  operation.",
        ));
    }
    for metadata in syntax.metadata {
        if metadata.column_match.is_none()
            && let Some(propagation) = &metadata.column_propagation
        {
            return Err(Error::invalid_clause(
                Some(propagation.span),
                format!(
                    "{} in set operations cannot be used without CORRESPONDING",
                    propagation_mode_name(metadata),
                ),
            ));
        }
    }
    if recursive {
        for metadata in syntax.metadata {
            validate_recursive_column_match(metadata)?;
        }
    }
    let first = syntax.first();
    let first_list = listed_identifiers(first)?;
    for metadata in &syntax.metadata[1..] {
        validate_same_operator(metadata, first, &first_list)?;
    }
    Ok(())
}

fn validate_recursive_column_match(metadata: &ast::SetOperationMetadata) -> Result<()> {
    use r::SetOperationColumnPropagationMode as P;
    if metadata.column_match.is_none()
        || metadata.column_list.is_none() && propagation_mode(metadata) == P::Strict
    {
        return Ok(());
    }
    Err(Error::invalid_clause(
        Some(metadata.span),
        if is_by_name(metadata) {
            "Only BY NAME is supported in recursive queries"
        } else {
            "Only STRICT CORRESPONDING is supported in recursive queries"
        },
    ))
}

fn propagation_mode_name(metadata: &ast::SetOperationMetadata) -> &'static str {
    use r::SetOperationColumnPropagationMode as P;
    match propagation_mode(metadata) {
        P::Full => "FULL",
        P::Left => "LEFT",
        P::Inner => "INNER",
        P::Strict if is_by_name(metadata) => "none",
        P::Strict => "STRICT",
    }
}

fn validate_same_operator(
    metadata: &ast::SetOperationMetadata,
    first: &ast::SetOperationMetadata,
    first_list: &[&ast::Identifier],
) -> Result<()> {
    let (at, message) =
        if metadata.op != first.op || metadata.all_or_distinct != first.all_or_distinct {
            let message = "Syntax error: Different set operations cannot be used in the same query \
                       without using parentheses for grouping";
            (Some(metadata.op_span), message.to_string())
        } else if metadata.column_match.as_ref().map(|m| m.mode)
            != first.column_match.as_ref().map(|m| m.mode)
        {
            let at = metadata
                .column_match
                .as_ref()
                .or(first.column_match.as_ref());
            let message = "Different set operation modifiers cannot be used in the same query \
                       without using parentheses for grouping";
            (at.map(|m| m.span), message.to_string())
        } else if propagation_mode(metadata) != propagation_mode(first) {
            let at = metadata.column_propagation.as_ref();
            let message = format!(
                "Different set operation modifiers ({} and {}) cannot be used in the same query \
             without using parentheses for grouping",
                propagation_mode_name(first),
                propagation_mode_name(metadata),
            );
            (
                at.or(first.column_propagation.as_ref()).map(|p| p.span),
                message,
            )
        } else if !same_names(&listed_identifiers(metadata)?, first_list) {
            let message = format!(
                "Different {} lists cannot be used in the same query without using parentheses for \
             grouping",
                by_name::list_name(first),
            );
            (metadata.column_list.as_ref().map(|l| l.span), message)
        } else {
            return Ok(());
        };
    Err(Error::invalid_clause(at, message))
}

/// The columns a BY NAME ON or CORRESPONDING BY list names; empty without a list.
fn listed_identifiers(metadata: &ast::SetOperationMetadata) -> Result<Vec<&ast::Identifier>> {
    let lists = metadata.column_list.iter();
    lists
        .flat_map(|list| &list.columns)
        .map(listed_identifier)
        .collect()
}

fn same_names(a: &[&ast::Identifier], b: &[&ast::Identifier]) -> bool {
    a.len() == b.len() && a.iter().zip(b).all(|(a, b)| a.name.eq_ignore_case(&b.name))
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

fn mismatched_column_count(
    at: Span,
    op_type: r::SetOperationType,
    syntax: &SetOperationSyntax<'_>,
    first: &[NamedColumn],
    (index, branch): (usize, &[NamedColumn]),
) -> Error {
    Error::invalid_clause(
        Some(at),
        format!(
            "Queries in {} have mismatched column count; {}{}, {}{}",
            op_type.sql(),
            syntax.branch_label(0),
            format_column_count(first),
            syntax.branch_label(index),
            format_column_count(branch),
        ),
    )
}

fn check_same_column_number(
    syntax: &SetOperationSyntax<'_>,
    branches: &[Branch],
    op_type: r::SetOperationType,
) -> Result<()> {
    let first = &branches[0].namelist;
    for (index, Branch { namelist, .. }) in branches.iter().enumerate() {
        if namelist.len() != first.len() {
            return Err(mismatched_column_count(
                syntax.branch_span(index),
                op_type,
                syntax,
                first,
                (index, namelist),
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

pub(super) fn table_statement_error(table: &ast::TableClause) -> Error {
    Error::feature_not_enabled(Some(table.span), "TABLE statements are not supported")
}

fn pipe_input_span(input: &ast::PipeSetInput) -> Span {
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
