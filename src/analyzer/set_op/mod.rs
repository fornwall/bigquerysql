use crate::ascii::AsciiCase as _;
mod by_name;
mod recursive;

use crate::analyzer::select::star::listed_identifier;
use crate::analyzer::types::{
    add_cast_or_convert_literal, is_untyped_null, set_operation_column_supertype,
};
use crate::analyzer::{
    Analyzer, NameList, NamedColumn, Scope, SharedNames, columns_of, functions, is_internal_alias,
    project_scan, shared_names,
};
use crate::ast;
use crate::error::{Error, Result, Span};
use crate::hash::HashMap;
use crate::resolved as r;
use crate::types::{Collation, Type};
use std::borrow::Cow;
use std::sync::Arc;

/// A set operation in standard or pipe syntax.
struct SetOperationSyntax<'a> {
    op_type: r::SetOperationType,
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
            op_type: operation_type(&op.metadata[0]),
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
            op_type: operation_type(metadata),
            metadata: std::slice::from_ref(metadata),
            inputs: Inputs::Pipe(arguments),
            span,
        }
    }

    fn first(&self) -> &'a ast::SetOperationMetadata {
        &self.metadata[0]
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
    pub(super) namelist: SharedNames,
    /// The position in `namelist` of each column of the set operation, or `None` where this
    /// branch pads it with NULL. Unset, the columns match by position.
    pub(super) positions: Option<Vec<Option<usize>>>,
}

impl Branch {
    pub(super) fn new((scan, namelist): (r::Scan, SharedNames)) -> Self {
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

impl Analyzer<'_> {
    pub(super) fn resolve_set_operation(
        &mut self,
        op: &ast::SetOperation,
    ) -> Result<(r::Scan, Scope)> {
        self.resolve_set_operation_scan(&SetOperationSyntax::standard(op), None)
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
            Some(Branch::new((scan, scope.columns))),
        )
    }

    fn resolve_set_operation_scan(
        &mut self,
        syntax: &SetOperationSyntax<'_>,
        pipe_input: Option<Branch>,
    ) -> Result<(r::Scan, Scope)> {
        validate_operators(syntax, false)?;
        let hint_list = self.resolve_hint(syntax.first().hint.as_ref())?;
        let mut branches = Vec::with_capacity(syntax.inputs.len() + 1);
        branches.extend(pipe_input);
        for index in 0..syntax.inputs.len() {
            branches.push(self.resolve_set_operation_input(syntax, index)?);
        }
        let (items, columns, names) = self.combine_branches(syntax, branches)?;
        reject_measures(&names, syntax)?;
        let scan = set_operation_scan(syntax, hint_list, items, columns);
        Ok((scan, self.scope_of(names)))
    }

    fn resolve_set_operation_input(
        &mut self,
        syntax: &SetOperationSyntax<'_>,
        index: usize,
    ) -> Result<Branch> {
        let alias = format!("{}{}", syntax.op_type.producer(), index + 1);
        let (scan, scope) = match syntax.inputs {
            Inputs::Standard(inputs) => match &inputs[index] {
                ast::QueryPrimary::Select(select) => {
                    self.resolve_select(select, None, None, &alias, false)
                }
                ast::QueryPrimary::Parenthesized(p) => self.resolve_query(&p.query, &alias),
                ast::QueryPrimary::Table { table, .. } => Err(table_statement_error(table)),
                ast::QueryPrimary::Aliased(aliased) => {
                    self.resolve_aliased_query_expression(aliased)
                }
            },
            Inputs::Pipe(arguments) => match &arguments[index] {
                ast::PipeSetInput::Query(query) => self.resolve_query(query, &alias),
                ast::PipeSetInput::Table(table) => Err(table_statement_error(table)),
            },
        }?;
        Ok(Branch::new((scan, scope.columns)))
    }

    /// Matches the branches' columns and casts each branch to the types they share. Returns the
    /// branches, and the set operation's columns without and with their names.
    fn combine_branches(
        &mut self,
        syntax: &SetOperationSyntax<'_>,
        mut branches: Vec<Branch>,
    ) -> Result<(
        Vec<r::SetOperationItem>,
        Vec<r::ResolvedColumn>,
        SharedNames,
    )> {
        for branch in &branches {
            self.recorded_column_access
                .extend(branch.namelist.iter().map(|nc| nc.column.id));
        }
        let by_name = syntax.first().column_match.is_some();
        let names = if by_name {
            by_name::match_branches(syntax, &mut branches)?
        } else {
            check_same_column_number(syntax, &branches)?;
            branches[0]
                .namelist
                .iter()
                .map(|nc| nc.name.clone())
                .collect()
        };
        let label = |index: usize| {
            if by_name {
                names[index].to_string()
            } else {
                (index + 1).to_string()
            }
        };
        let supertypes = column_supertypes(
            &branches,
            names.len(),
            &label,
            syntax.op_type,
            syntax.branch_span(1),
        )?;
        let collations = merge_collations(syntax, &branches, names.len())?;

        let producer = syntax.op_type.producer();
        let value_table = branches[0].namelist.is_value_table();
        let columns = names
            .into_iter()
            .zip(supertypes.into_iter().zip(collations))
            .enumerate();
        let namelist = shared_names(columns.map(|(index, (name, (ty, collation)))| {
            let column = self.new_column_with_collation(producer, name.clone(), ty, collation);
            match branches[0].column(index) {
                None => NamedColumn::implicit_of(column),
                Some(_) if value_table => NamedColumn::value_table_of(column),
                Some(source) => NamedColumn::as_explicit_as(source, name, column),
            }
        }));
        let column_list: Vec<r::ResolvedColumn> = columns_of(&namelist);
        self.recorded_column_access
            .extend(column_list.iter().map(|c| c.id));

        // Every branch is cast before one is padded, which the column ids show.
        let mut items = Vec::with_capacity(branches.len());
        for (index, branch) in branches.iter_mut().enumerate() {
            items.push(self.cast_branch(branch, &column_list, (producer, index))?);
        }
        for (item, branch) in items.iter_mut().zip(&branches) {
            self.pad_and_reorder(item, branch, &column_list);
        }
        Ok((items, column_list, namelist))
    }

    /// Casts the columns `branch` gives the set operation to the types of `column_list`, keeping
    /// the others. The item takes the branch's scan and has the branch's own columns.
    fn cast_branch(
        &mut self,
        branch: &mut Branch,
        column_list: &[r::ResolvedColumn],
        producer: (&str, usize),
    ) -> Result<r::SetOperationItem> {
        let mut targets: Vec<&Type> = branch.namelist.iter().map(|nc| &nc.column.ty).collect();
        for (index, column) in column_list.iter().enumerate() {
            if let Some(at) = branch.position(index) {
                targets[at] = &column.ty;
            }
        }
        let (exprs, columns) =
            self.cast_columns(&branch.scan, &branch.namelist, &targets, producer)?;
        let mut scan = std::mem::replace(&mut branch.scan, r::Scan::SingleRow);
        if !exprs.is_empty() {
            scan = project_scan(scan, exprs, columns.clone());
        }
        Ok(r::SetOperationItem {
            scan: r::Spine::new(scan),
            output_column_list: columns,
        })
    }

    /// Pads and reorders the columns of the `item` cast from `branch`, if it matches by name.
    fn pad_and_reorder(
        &mut self,
        item: &mut r::SetOperationItem,
        branch: &Branch,
        column_list: &[r::ResolvedColumn],
    ) {
        let Some(positions) = &branch.positions else {
            return;
        };
        let mut exprs = Vec::new();
        let output_column_list: Vec<r::ResolvedColumn> = column_list
            .iter()
            .zip(positions)
            .map(|(column, at)| {
                if let Some(at) = *at {
                    return item.output_column_list[at].clone();
                }
                let null = self.new_column(
                    "$null_column_for_outer_set_op",
                    column.name.clone(),
                    column.ty.clone(),
                );
                self.recorded_column_access.insert(null.id);
                exprs.push(r::ComputedColumn {
                    column: null.clone(),
                    expr: r::Expr::literal(r::Value::Null, column.ty.clone()),
                });
                null
            })
            .collect();
        item.output_column_list.clone_from(&output_column_list);
        if output_column_list == item.scan.column_list() {
            debug_assert!(exprs.is_empty(), "a padded branch cannot already match");
            return;
        }
        let input = std::mem::replace(&mut *item.scan, r::Scan::SingleRow);
        *item.scan = r::Scan::Project(r::ProjectScan {
            hint_list: Vec::new(),
            input: r::Spine::new(input),
            exprs,
            column_list: output_column_list,
            node_source: Some(r::NodeSource::SetOperationCorresponding),
        });
    }

    /// Computes a cast for each of a branch's columns that is not of its target type, returning
    /// the casts and the columns that then hold the branch's values. The operation's producer and
    /// the branch's place in it name the producer of the casts.
    pub(super) fn cast_columns(
        &mut self,
        scan: &r::Scan,
        namelist: &[NamedColumn],
        targets: &[&Type],
        (producer, index): (&str, usize),
    ) -> Result<(Vec<r::ComputedColumn>, Vec<r::ResolvedColumn>)> {
        let mut columns: Vec<_> = columns_of(namelist);
        let mut casts = Vec::new();
        let mut computed = None;
        let mut cast_producer: Option<Arc<str>> = None;
        for (column, target) in columns.iter_mut().zip(targets) {
            if column.ty.equals(target) {
                continue;
            }
            let value = value_of(computed.get_or_insert_with(|| computed_exprs(scan)), column);
            let expr = if is_untyped_null(&value) {
                r::Expr::literal(r::Value::Null, (*target).clone())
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
            let cast_producer =
                cast_producer.get_or_insert_with(|| format!("{producer}{}_cast", index + 1).into());
            let cast = self.new_column_with_collation(
                Arc::clone(cast_producer),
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

/// Refuses a set operation with a column of measures. The ones that compare their rows have
/// refused the type already.
fn reject_measures(columns: &NameList, syntax: &SetOperationSyntax<'_>) -> Result<()> {
    let mut columns = columns.iter().zip(1..);
    let Some((named, position)) = columns.find(|(named, _)| named.column.ty.contains_measure())
    else {
        return Ok(());
    };
    let ty = &named.column.ty;
    reject!(
        syntax.span,
        "Column {} of type {ty} cannot propagate through {}{}",
        if is_internal_alias(&named.name) || named.name.is_empty() {
            format!("at position {position}")
        } else {
            named.name.to_string()
        },
        syntax.op_type.sql().replace(' ', "_"),
        match ty {
            Type::Measure(_) => "",
            _ => " because it contains a MEASURE type",
        }
    );
}

fn set_operation_scan(
    syntax: &SetOperationSyntax<'_>,
    hint_list: Vec<r::ResolvedOption>,
    input_item_list: Vec<r::SetOperationItem>,
    column_list: Vec<r::ResolvedColumn>,
) -> r::Scan {
    use r::SetOperationColumnMatchMode as Match;
    r::Scan::SetOperation(r::SetOperationScan {
        hint_list,
        op_type: syntax.op_type,
        column_match_mode: match syntax.first().column_match.as_ref().map(|m| m.mode) {
            None => Match::ByPosition,
            Some(ast::ColumnMatchMode::Corresponding | ast::ColumnMatchMode::ByName) => {
                Match::Corresponding
            }
            Some(ast::ColumnMatchMode::CorrespondingBy | ast::ColumnMatchMode::ByNameOn) => {
                Match::CorrespondingBy
            }
        },
        input_item_list,
        column_list,
    })
}

/// The type each column of a set operation has: the supertype of what the branches compute for
/// it, so that a literal coerces as one. `label` names a column in errors.
pub(super) fn column_supertypes(
    branches: &[Branch],
    column_count: usize,
    label: &dyn Fn(usize) -> String,
    op_type: r::SetOperationType,
    at: Span,
) -> Result<Vec<Type>> {
    let computed: Vec<_> = branches.iter().map(|b| computed_exprs(&b.scan)).collect();
    let mut values: Vec<Cow<'_, r::Expr>> = Vec::with_capacity(branches.len());
    let mut types = Vec::with_capacity(column_count);
    for index in 0..column_count {
        values.clear();
        values.extend(branches.iter().zip(&computed).map(|(branch, computed)| {
            match branch.column(index) {
                Some(named) => value_of(computed, &named.column),
                None => Cow::Owned(r::Expr::literal(r::Value::Null, Type::Int64)),
            }
        }));
        let ty = set_operation_column_supertype(&values, &|| label(index), op_type, at)?;
        types.push(ty);
    }
    Ok(types)
}

/// The expressions the last projection of `scan` computes, by column id.
fn computed_exprs(scan: &r::Scan) -> HashMap<usize, &r::Expr> {
    match scan {
        r::Scan::Project(project) => project
            .exprs
            .iter()
            .map(|computed| (computed.column.id, &computed.expr))
            .collect(),
        r::Scan::GraphLinear(linear) => linear.scan_list.last().map_or_default(computed_exprs),
        _ => HashMap::default(),
    }
}

fn value_of<'a>(
    computed: &HashMap<usize, &'a r::Expr>,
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
                        syntax.span,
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

fn propagation_mode(metadata: &ast::SetOperationMetadata) -> ast::ColumnPropagationMode {
    use ast::ColumnPropagationMode as P;
    if let Some(propagation) = &metadata.column_propagation {
        return propagation.mode;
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
        reject!(
            hint.span,
            "Syntax error: Hints on set operations must appear on the first  operation."
        );
    }
    for metadata in syntax.metadata {
        if metadata.column_match.is_none()
            && let Some(propagation) = &metadata.column_propagation
        {
            reject!(
                propagation.span,
                "{} in set operations cannot be used without CORRESPONDING",
                propagation_mode_name(metadata)
            );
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
    use ast::ColumnPropagationMode as P;
    if metadata.column_match.is_none()
        || metadata.column_list.is_none() && propagation_mode(metadata) == P::Strict
    {
        return Ok(());
    }
    Err(invalid!(
        metadata.span,
        "{}",
        if is_by_name(metadata) {
            "Only BY NAME is supported in recursive queries"
        } else {
            "Only STRICT CORRESPONDING is supported in recursive queries"
        }
    ))
}

fn propagation_mode_name(metadata: &ast::SetOperationMetadata) -> &'static str {
    use ast::ColumnPropagationMode as P;
    match propagation_mode(metadata) {
        P::Strict if is_by_name(metadata) => "none",
        mode => mode.label(),
    }
}

fn validate_same_operator(
    metadata: &ast::SetOperationMetadata,
    first: &ast::SetOperationMetadata,
    first_list: &[&ast::Identifier],
) -> Result<()> {
    let (at, message) = if metadata.operator() != first.operator() {
        let message = "Syntax error: Different set operations cannot be used in the same query \
                       without using parentheses for grouping";
        (Some(metadata.op.span), message.to_string())
    } else if metadata.column_match.as_ref().map(|m| m.mode)
        != first.column_match.as_ref().map(|m| m.mode)
    {
        let at = metadata
            .column_match
            .as_ref()
            .or(first.column_match.as_ref());
        let message = "Different set operation modifiers cannot be used in the same query without \
                       using parentheses for grouping";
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
    Err(invalid!(at, "{message}"))
}

/// The columns a BY NAME ON or CORRESPONDING BY list names; empty without a list.
fn listed_identifiers(metadata: &ast::SetOperationMetadata) -> Result<Vec<&ast::Identifier>> {
    let lists = metadata.column_list.iter();
    lists.flatten().map(listed_identifier).collect()
}

fn same_names(a: &[&ast::Identifier], b: &[&ast::Identifier]) -> bool {
    a.len() == b.len() && a.iter().zip(b).all(|(a, b)| a.name.eq_ignore_case(&b.name))
}

pub(super) fn operation_type(metadata: &ast::SetOperationMetadata) -> r::SetOperationType {
    use ast::AllOrDistinct::{All, Distinct};
    match metadata.operator() {
        (ast::SetOpType::Union, All) => r::SetOperationType::UnionAll,
        (ast::SetOpType::Union, Distinct) => r::SetOperationType::UnionDistinct,
        (ast::SetOpType::Intersect, All) => r::SetOperationType::IntersectAll,
        (ast::SetOpType::Intersect, Distinct) => r::SetOperationType::IntersectDistinct,
        (ast::SetOpType::Except, All) => r::SetOperationType::ExceptAll,
        (ast::SetOpType::Except, Distinct) => r::SetOperationType::ExceptDistinct,
    }
}

fn mismatched_column_count(
    syntax: &SetOperationSyntax<'_>,
    first: &NameList,
    (index, branch): (usize, &NameList),
) -> Error {
    invalid!(
        syntax.branch_span(index),
        "Queries in {} have mismatched column count; {}{}, {}{}",
        syntax.op_type.sql(),
        syntax.branch_label(0),
        format_column_count(first),
        syntax.branch_label(index),
        format_column_count(branch)
    )
}

fn check_same_column_number(syntax: &SetOperationSyntax<'_>, branches: &[Branch]) -> Result<()> {
    let first = &branches[0].namelist;
    for (index, Branch { namelist, .. }) in branches.iter().enumerate() {
        if namelist.len() != first.len() {
            return Err(mismatched_column_count(syntax, first, (index, namelist)));
        }
    }
    Ok(())
}

fn format_column_count(namelist: &NameList) -> String {
    if namelist.is_value_table() {
        return " is value table with 1 column".to_string();
    }
    match namelist.len() {
        1 => " has 1 column".to_string(),
        count => format!(" has {count} columns"),
    }
}

pub(super) fn table_statement_error(table: &ast::TableClause) -> Error {
    super::tvf::unsupported_table_clause(table)
        .unwrap_or_else(|| invalid!(table.span, "TABLE statements are not supported"))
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
