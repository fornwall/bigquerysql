mod by_name;
pub(super) use by_name::column_names_to_string;
mod recursive;

use super::*;
use crate::analyzer::select::star::listed_identifier;
use crate::analyzer::types::{add_cast_or_convert_literal, set_operation_column_supertype};

/// A set operation in standard or pipe syntax.
pub(super) struct SetOperationSyntax<'a> {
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

impl<'a> SetOperationSyntax<'a> {
    pub(super) fn standard(op: &'a ast::SetOperation) -> Self {
        SetOperationSyntax {
            op_type: operation_type(&op.metadata[0]),
            metadata: &op.metadata,
            inputs: Inputs::Standard(&op.inputs),
            span: op.span,
        }
    }

    pub(super) fn pipe(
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

    fn input_count(&self) -> usize {
        match self.inputs {
            Inputs::Standard(inputs) => inputs.len(),
            Inputs::Pipe(arguments) => arguments.len(),
        }
    }

    fn branch_span(&self, index: usize) -> Span {
        match (self.inputs, index) {
            (Inputs::Standard(inputs), _) => match &inputs[index] {
                ast::QueryPrimary::Parenthesized(p) => p.query.span,
                other => other.span(),
            },
            (Inputs::Pipe(_), 0) => self.span,
            (Inputs::Pipe(arguments), _) => match &arguments[index - 1] {
                ast::PipeSetInput::Query(query) => query.span,
                ast::PipeSetInput::Table(table) => table.span,
            },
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
    /// The position of each output column in this branch, or `None` for NULL; unset, by position.
    pub(super) positions: Option<Vec<Option<usize>>>,
}

impl Branch {
    pub(super) fn new((scan, namelist): (r::Scan, SharedNames)) -> Self {
        let positions = None;
        Branch {
            scan,
            namelist,
            positions,
        }
    }

    fn position(&self, index: usize) -> Option<usize> {
        let positions = self.positions.as_ref();
        positions.map_or(Some(index), |positions| positions[index])
    }

    fn column(&self, index: usize) -> Option<&NamedColumn> {
        self.position(index).map(|at| &self.namelist[at])
    }
}

impl Analyzer<'_> {
    pub(super) fn resolve_set_operation(
        &mut self,
        syntax: &SetOperationSyntax<'_>,
        pipe_input: Option<Branch>,
    ) -> Result<(r::Scan, Scope)> {
        validate_operators(syntax, false)?;
        let hint_list = self.resolve_hint(syntax.first().hint.as_ref())?;
        let mut branches = Vec::with_capacity(syntax.input_count() + 1);
        branches.extend(pipe_input);
        for index in 0..syntax.input_count() {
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
        let alias = numbered_name(syntax.op_type.producer(), index + 1);
        let (scan, scope) = match syntax.inputs {
            Inputs::Standard(inputs) => match &inputs[index] {
                ast::QueryPrimary::Select(select) => {
                    self.resolve_select(select, None, None, &alias, false)
                }
                ast::QueryPrimary::Parenthesized(p) => self.resolve_query(&p.query, &alias),
                ast::QueryPrimary::Table { table, .. } => Err(table_statement_error(table)),
                ast::QueryPrimary::Aliased(aliased) => self.resolve_aliased_query(aliased),
            },
            Inputs::Pipe(arguments) => match &arguments[index] {
                ast::PipeSetInput::Query(query) => self.resolve_query(query, &alias),
                ast::PipeSetInput::Table(table) => Err(table_statement_error(table)),
            },
        }?;
        Ok(Branch::new((scan, scope.columns)))
    }

    /// Matches the columns of the branches and casts them to the types they share.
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
            let columns = branch.namelist.iter().map(|named| &named.column);
            self.recorded_column_access.extend(columns);
        }
        let by_name = syntax.first().column_match.is_some();
        let names = if by_name {
            by_name::match_branches(syntax, &mut branches)?
        } else {
            let first = &branches[0].namelist;
            for (index, branch) in branches.iter().enumerate() {
                check_column_count(syntax, first, index, &branch.namelist)?;
            }
            first.iter().map(|named| named.name.clone()).collect()
        };
        let label = |index: usize| {
            if by_name {
                names[index].to_string()
            } else {
                (index + 1).to_string()
            }
        };
        let (count, at) = (names.len(), syntax.branch_span(1));
        let supertypes = column_supertypes(&branches, count, &label, syntax.op_type, at)?;
        let collations = merge_collations(syntax, &branches, count)?;

        let producer = syntax.op_type.producer();
        let value_table = branches[0].namelist.is_value_table();
        let types = supertypes.into_iter().zip(collations);
        let columns = names.into_iter().zip(types).enumerate();
        let namelist = shared_names(columns.map(|(index, (name, (ty, collation)))| {
            let column = self.new_column_with_collation(producer, name.clone(), ty, collation);
            match branches[0].column(index) {
                None => NamedColumn::implicit(name, column),
                Some(_) if value_table => NamedColumn::value_table_of(column),
                Some(source) => NamedColumn::as_explicit_as(source, name, column),
            }
        }));
        let column_list: Vec<r::ResolvedColumn> = columns_of(&namelist);
        self.recorded_column_access.extend(&column_list);

        let mut items = Vec::with_capacity(branches.len());
        for (index, branch) in branches.into_iter().enumerate() {
            items.push(self.item_of_branch(branch, &column_list, (producer, index))?);
        }
        Ok((items, column_list, namelist))
    }

    /// Casts, pads and reorders the columns `branch` gives the set operation.
    fn item_of_branch(
        &mut self,
        branch: Branch,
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
        let mut scan = branch.scan;
        if !exprs.is_empty() {
            scan = project_scan(scan, exprs, columns.clone());
        }
        let Some(positions) = &branch.positions else {
            let (scan, output_column_list) = (r::Spine::new(scan), columns);
            return Ok(r::SetOperationItem {
                scan,
                output_column_list,
            });
        };
        let mut exprs = Vec::new();
        let mut output_column_list = Vec::with_capacity(column_list.len());
        for (column, at) in column_list.iter().zip(positions) {
            if let Some(at) = *at {
                output_column_list.push(columns[at].clone());
                continue;
            }
            let null = r::Expr::literal(r::Value::Null, column.ty.clone());
            let name = column.name.clone();
            let null = self.compute_column("$null_column_for_outer_set_op", name, null);
            self.recorded_column_access.insert(null.column.id);
            output_column_list.push(null.column.clone());
            exprs.push(null);
        }
        if output_column_list != scan.column_list() {
            scan = r::Scan::Project(r::ProjectScan {
                hint_list: Vec::new(),
                input: r::Spine::new(scan),
                exprs,
                column_list: output_column_list.clone(),
                node_source: Some(r::NodeSource::SetOperationCorresponding),
            });
        }
        let scan = r::Spine::new(scan);
        Ok(r::SetOperationItem {
            scan,
            output_column_list,
        })
    }

    /// Computes the casts of a branch's columns, and the columns that then hold its values.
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
        let mut cast_producer = None;
        for (column, target) in columns.iter_mut().zip(targets) {
            if column.ty.equals(target) {
                continue;
            }
            let value = value_of(computed.get_or_insert_with(|| computed_exprs(scan)), column);
            let (source, literal_at) = if matches!(*value, r::Expr::Literal { .. }) {
                let written = self.literal_column_spans.get(&column.id);
                (value.into_owned(), written.copied())
            } else {
                (r::Expr::local_column_ref(column.clone()), None)
            };
            let expr = add_cast_or_convert_literal(source, target, self.fold_env(), literal_at)?;
            let cast_producer =
                cast_producer.get_or_insert_with(|| format!("{producer}{}_cast", index + 1));
            let (name, ty) = (column.name.clone(), Type::clone(target));
            let collation = column.collation.clone();
            *column = self.new_column_with_collation(cast_producer, name, ty, collation);
            self.recorded_column_access.insert(column.id);
            let column = column.clone();
            casts.push(r::ComputedColumn { column, expr });
        }
        Ok((casts, columns))
    }
}

/// The set operations that compare their rows have refused the type already.
fn reject_measures(columns: &NameList, syntax: &SetOperationSyntax<'_>) -> Result<()> {
    for (NamedColumn { name, column, .. }, position) in columns.iter().zip(1..) {
        let ty = &column.ty;
        if !ty.contains_measure() {
            continue;
        }
        let column = if is_internal_alias(name) || name.is_empty() {
            format!("at position {position}")
        } else {
            name.to_string()
        };
        let operation = syntax.op_type.sql().replace(' ', "_");
        let why = match ty {
            Type::Measure(_) => "",
            _ => " because it contains a MEASURE type",
        };
        reject!(
            syntax.span,
            "Column {column} of type {ty} cannot propagate through {operation}{why}"
        );
    }
    Ok(())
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

/// The supertype of what the branches compute, so that a literal coerces as one.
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
        r::Scan::Project(project) => {
            let computed = project.exprs.iter();
            computed.map(|it| (it.column.id, &it.expr)).collect()
        }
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
            let (column, item) = (index + 1, item + 1);
            let place = || format!("column {column}, item {item} of set operation scan");
            merge_collation(accumulated, &named.column.collation, syntax.span, &place)?;
        }
    }
    Ok(merged)
}

/// Merges the collation that a scan reads at `place` into that of the places before it.
fn merge_collation(
    accumulated: &mut Collation,
    collation: &Collation,
    scan: Span,
    place: &dyn Fn() -> String,
) -> Result<()> {
    functions::merge_collation(accumulated, collation).map_err(|(incoming, accumulated)| {
        let [incoming, accumulated] =
            [&incoming, &accumulated].map(functions::scalar_collation_name);
        let place = place();
        mismatch!(
            scan,
            "Collation conflict: \"{incoming}\" vs. \"{accumulated}\"; in {place}"
        )
    })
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

/// A recursive UNION matches columns by name only under the strict modes.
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
    let supported = if is_by_name(metadata) {
        "BY NAME"
    } else {
        "STRICT CORRESPONDING"
    };
    reject!(
        metadata.span,
        "Only {supported} is supported in recursive queries"
    );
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
    let matching = [metadata, first].map(|metadata| metadata.column_match.as_ref());
    let propagation = [metadata, first].map(|metadata| metadata.column_propagation.as_ref());
    if metadata.operator() != first.operator() {
        reject!(
            metadata.op.span,
            "Syntax error: Different set operations cannot be used in the same query without \
             using parentheses for grouping"
        );
    }
    if matching[0].map(|m| m.mode) != matching[1].map(|m| m.mode) {
        reject!(
            matching[0].or(matching[1]).map(|m| m.span),
            "Different set operation modifiers cannot be used in the same query without using \
             parentheses for grouping"
        );
    }
    if propagation_mode(metadata) != propagation_mode(first) {
        reject!(
            propagation[0].or(propagation[1]).map(|p| p.span),
            "Different set operation modifiers ({} and {}) cannot be used in the same query \
             without using parentheses for grouping",
            propagation_mode_name(first),
            propagation_mode_name(metadata)
        );
    }
    if !same_names(&listed_identifiers(metadata)?, first_list) {
        reject!(
            metadata.column_list.as_ref().map(|l| l.span),
            "Different {} lists cannot be used in the same query without using parentheses for \
             grouping",
            by_name::list_name(first)
        );
    }
    Ok(())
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
    use ast::SetOpType::{Except, Intersect, Union};
    use r::SetOperationType as Resolved;
    match metadata.operator() {
        (Union, All) => Resolved::UnionAll,
        (Union, Distinct) => Resolved::UnionDistinct,
        (Intersect, All) => Resolved::IntersectAll,
        (Intersect, Distinct) => Resolved::IntersectDistinct,
        (Except, All) => Resolved::ExceptAll,
        (Except, Distinct) => Resolved::ExceptDistinct,
    }
}

fn check_column_count(
    syntax: &SetOperationSyntax<'_>,
    first: &NameList,
    index: usize,
    branch: &NameList,
) -> Result<()> {
    if branch.len() != first.len() {
        let operation = syntax.op_type.sql();
        let [first, branch] = [(0, first), (index, branch)]
            .map(|(at, columns)| syntax.branch_label(at) + &format_column_count(columns));
        reject!(
            syntax.branch_span(index),
            "Queries in {operation} have mismatched column count; {first}, {branch}"
        );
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
    tvf::unsupported_table_clause(table)
        .unwrap_or_else(|| invalid!(table.span, "TABLE statements are not supported"))
}

impl r::SetOperationType {
    /// The operator in SQL, and the producer of its columns.
    fn names(self) -> (&'static str, &'static str) {
        match self {
            Self::UnionAll => ("UNION ALL", "$union_all"),
            Self::UnionDistinct => ("UNION DISTINCT", "$union_distinct"),
            Self::IntersectAll => ("INTERSECT ALL", "$intersect_all"),
            Self::IntersectDistinct => ("INTERSECT DISTINCT", "$intersect_distinct"),
            Self::ExceptAll => ("EXCEPT ALL", "$except_all"),
            Self::ExceptDistinct => ("EXCEPT DISTINCT", "$except_distinct"),
        }
    }

    pub(super) fn sql(self) -> &'static str {
        self.names().0
    }

    fn producer(self) -> &'static str {
        self.names().1
    }
}
