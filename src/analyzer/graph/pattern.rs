use std::collections::HashMap;

use crate::ast;
use crate::catalog::PropertyGraph;
use crate::error::{AnalysisKind, Error, Result, Span};
use crate::resolved as r;

use super::super::{Analyzer, MAX_EXPR_RESOLUTION_DEPTH, NamedColumn};
use crate::analyzer::expr::literal::{invalid_int_literal, parse_int_literal};

mod cost;
mod element;
mod expression;
mod filter;
mod label;
mod path;
mod quantifier;

use filter::is_graph_group_variable;

struct PathInput {
    scans: Vec<r::Scan>,
    names: Vec<NamedColumn>,
    element_columns: Vec<r::ResolvedColumn>,
}

impl PathInput {
    fn push(&mut self, bound: element::BoundElement) {
        self.element_columns.push(bound.named.column.clone());
        self.names.push(bound.named);
        self.scans.push(bound.scan);
    }
}

#[derive(Default)]
struct PathInfo {
    min_node_count: i64,
    min_path_length: i64,
    child_is_quantified: bool,
    has_edge_cost: bool,
}

#[derive(Clone, Copy)]
struct QuantifierInfo {
    lower_literal: Option<i64>,
    upper_literal: Option<i64>,
    unbounded: bool,
}

impl Analyzer<'_> {
    pub(super) fn resolve_graph_pattern(
        &mut self,
        graph: &dyn PropertyGraph,
        pattern: &ast::GraphPattern,
        working_names: &[NamedColumn],
    ) -> Result<(r::Scan, Vec<NamedColumn>)> {
        let (path_scans, path_names) =
            self.resolve_graph_pattern_paths(graph, pattern, working_names)?;
        self.finish_graph_pattern(pattern, working_names, path_scans, path_names)
    }

    fn resolve_graph_pattern_paths(
        &mut self,
        graph: &dyn PropertyGraph,
        pattern: &ast::GraphPattern,
        working_names: &[NamedColumn],
    ) -> Result<(Vec<r::Scan>, Vec<NamedColumn>)> {
        self.validate_graph_pattern_frontier(pattern)?;
        let labels = label::NamedLabels::for_pattern(graph, pattern)?;
        let mut path_scans = Vec::with_capacity(pattern.paths.len());
        let mut path_names = Vec::new();
        for path in &pattern.paths {
            let (scan, mut names) =
                self.resolve_top_level_graph_path(graph, path, &labels, working_names)?;
            path_names.append(&mut names);
            path_scans.push(scan);
        }
        Ok((path_scans, path_names))
    }

    fn resolve_top_level_graph_path(
        &mut self,
        graph: &dyn PropertyGraph,
        path: &ast::GraphPathPattern,
        labels: &label::NamedLabels<'_>,
        working_names: &[NamedColumn],
    ) -> Result<(r::Scan, Vec<NamedColumn>)> {
        let resolved = self.resolve_graph_path_subset(graph, path, labels, working_names)?;
        if !cost::has_edge_cost(&resolved.0) {
            return Ok(resolved);
        }
        let (mut scan, names) =
            self.resolve_graph_path_subset(graph, path, labels, working_names)?;
        self.widen_top_level_graph_path_costs(&mut scan)?;
        Ok((scan, names))
    }

    fn finish_graph_pattern(
        &mut self,
        pattern: &ast::GraphPattern,
        working_names: &[NamedColumn],
        path_scans: Vec<r::Scan>,
        path_names: Vec<NamedColumn>,
    ) -> Result<(r::Scan, Vec<NamedColumn>)> {
        let (output_names, mut filters) =
            self.prepare_graph_pattern_names(pattern, working_names, path_names)?;
        let where_scope = self.graph_scope(&output_names);
        let where_filter =
            self.resolve_graph_where_clause(pattern.where_clause.as_deref(), &where_scope, true)?;
        filters.extend(where_filter);
        self.finish_graph_pattern_scan(path_scans, output_names, filters, pattern.span)
    }

    fn prepare_graph_pattern_names(
        &self,
        pattern: &ast::GraphPattern,
        working_names: &[NamedColumn],
        path_names: Vec<NamedColumn>,
    ) -> Result<(Vec<NamedColumn>, Vec<r::Expr>)> {
        let (path_names, path_filter) = self.resolve_multiply_declared_graph_names(
            &path_names,
            0,
            pattern.span,
            "GraphPattern",
        )?;
        reject_a_redeclared_group_variable(working_names, &path_names, pattern.span)?;
        let (output_names, working_filter) =
            self.merge_reversed_multiply_declared_names(path_names, working_names, pattern.span)?;
        Ok((
            output_names,
            [path_filter, working_filter]
                .into_iter()
                .flatten()
                .collect(),
        ))
    }

    fn finish_graph_pattern_scan(
        &self,
        path_scans: Vec<r::Scan>,
        output_names: Vec<NamedColumn>,
        filters: Vec<r::Expr>,
        span: Span,
    ) -> Result<(r::Scan, Vec<NamedColumn>)> {
        let filter_expr = self.combine_graph_filter_exprs(filters, span)?;
        let column_list = path_scans
            .iter()
            .flat_map(|scan| scan.column_list().iter().cloned())
            .collect();
        Ok((
            r::Scan::GraphPattern(Box::new(r::GraphPatternScan {
                hint_list: Vec::new(),
                input_scan_list: path_scans,
                filter_expr,
                input_scan: None,
                optional: false,
                column_list,
            })),
            output_names,
        ))
    }

    fn resolve_graph_path_subset(
        &mut self,
        graph: &dyn PropertyGraph,
        path: &ast::GraphPathPattern,
        labels: &label::NamedLabels<'_>,
        working_names: &[NamedColumn],
    ) -> Result<(r::Scan, Vec<NamedColumn>)> {
        let mut input = PathInput {
            scans: Vec::with_capacity(path.factors.len() + 2),
            names: Vec::new(),
            element_columns: Vec::new(),
        };
        let mut previous_was_edge = false;
        for factor in &path.factors {
            if matches!(factor, ast::GraphPathBase::Edge(_))
                && (input.scans.is_empty() || previous_was_edge)
            {
                self.append_anonymous_graph_node(graph, factor.span(), &mut input)?;
            }
            let bound = match factor {
                ast::GraphPathBase::Node(node) => {
                    self.bind_graph_node(graph, node, labels, working_names)
                }
                ast::GraphPathBase::Edge(edge) => {
                    self.bind_graph_edge(graph, edge, labels, working_names)
                }
                ast::GraphPathBase::Path(subpath) => {
                    let (scan, mut names) =
                        self.resolve_graph_path_subset(graph, subpath, labels, working_names)?;
                    input.element_columns.extend(
                        scan.column_list()
                            .iter()
                            .filter(|column| !matches!(column.ty, crate::types::Type::GraphPath(_)))
                            .cloned(),
                    );
                    input.names.append(&mut names);
                    input.scans.push(scan);
                    previous_was_edge = false;
                    continue;
                }
            }?;
            input.push(bound);
            previous_was_edge = matches!(factor, ast::GraphPathBase::Edge(_));
        }
        if previous_was_edge {
            self.append_anonymous_graph_node(graph, path.span, &mut input)?;
        }
        self.finish_graph_path_subset(graph, path, working_names, input)
    }

    fn append_anonymous_graph_node(
        &mut self,
        graph: &dyn PropertyGraph,
        span: Span,
        input: &mut PathInput,
    ) -> Result<()> {
        input.push(self.bind_anonymous_graph_node(graph, span)?);
        Ok(())
    }

    fn finish_graph_path_subset(
        &mut self,
        graph: &dyn PropertyGraph,
        path: &ast::GraphPathPattern,
        working_names: &[NamedColumn],
        input: PathInput,
    ) -> Result<(r::Scan, Vec<NamedColumn>)> {
        let PathInput {
            scans: mut input_scan_list,
            mut names,
            element_columns,
        } = input;
        let is_node = |column: &&r::ResolvedColumn| {
            matches!(
                &column.ty,
                crate::types::Type::GraphElement(element) if element.is_node()
            )
        };
        let unquantified_head = element_columns
            .iter()
            .find(is_node)
            .expect("validated graph path has a head node")
            .clone();
        let unquantified_tail = element_columns
            .iter()
            .rev()
            .find(is_node)
            .expect("validated graph path has a tail node")
            .clone();
        let path_column = path.path_name.as_ref().map(|path_name| {
            let named = self.bind_named_graph_path(graph, path_name, &element_columns);
            names.push(named.clone());
            named.column
        });
        let (names, multiply_declared_filter) =
            self.resolve_multiply_declared_graph_names(&names, 0, path.span, "GraphPathPattern")?;
        let where_filter = self.resolve_graph_where_clause(
            path.where_clause.as_deref(),
            &self.graph_pattern_filter_scope(&names, working_names),
            true,
        )?;
        let filter_expr =
            self.combine_graph_filters([multiply_declared_filter, where_filter], path.span)?;
        let path_cost = self.normalize_graph_path_costs(&mut input_scan_list, path.span)?;
        let (quantifier, group_variable_list, names, head, tail, mut column_list) =
            if let Some(quantifier) = path.quantifier.as_deref() {
                let quantifier = self.resolve_graph_path_quantifier(quantifier)?;
                let (group_names, group_variables) = self.quantify_graph_names(&names);
                let head = self.graph_path_endpoint("$head", unquantified_head.ty.clone());
                let tail = self.graph_path_endpoint("$tail", unquantified_tail.ty.clone());
                let mut columns = Vec::with_capacity(group_names.len() + 2);
                columns.push(head.clone());
                columns.extend(group_names.iter().map(|named| named.column.clone()));
                columns.push(tail.clone());
                (
                    Some(quantifier),
                    group_variables,
                    group_names,
                    head,
                    tail,
                    columns,
                )
            } else {
                (
                    None,
                    Vec::new(),
                    names,
                    unquantified_head,
                    unquantified_tail,
                    element_columns,
                )
            };
        if let Some(path_column) = &path_column {
            column_list.push(path_column.clone());
        }
        let path_mode = self.resolve_graph_path_mode(path.path_mode.as_ref());
        let search_prefix = self.resolve_graph_path_search_prefix(path.search_prefix.as_deref())?;
        let path_hint_list = self.resolve_hint(path.hint.as_deref())?;
        Ok((
            r::Scan::GraphPath(Box::new(r::GraphPathScan {
                input_scan_list,
                filter_expr,
                path: path_column,
                head,
                tail,
                path_hint_list,
                quantifier,
                group_variable_list,
                path_mode,
                search_prefix,
                path_cost,
                column_list,
            })),
            names,
        ))
    }

    pub(super) fn validate_graph_table_body_frontier(
        &self,
        body: &ast::GraphTableBody,
    ) -> Result<()> {
        match body {
            ast::GraphTableBody::Match { match_op, .. } => {
                self.validate_graph_pattern_frontier(&match_op.pattern)
            }
            ast::GraphTableBody::Block(ops) => self.validate_gql_patterns_frontier(ops),
        }
    }

    pub(super) fn validate_gql_patterns_frontier(&self, ops: &ast::GqlOperatorList) -> Result<()> {
        for op in &ops.ops {
            match op {
                ast::GqlOperator::Match(match_op) => {
                    self.validate_graph_pattern_frontier(&match_op.pattern)?;
                }
                ast::GqlOperator::List(nested) => {
                    self.validate_gql_patterns_frontier(nested)?;
                }
                ast::GqlOperator::SetOperation(set) => {
                    for input in &set.inputs {
                        self.validate_gql_patterns_frontier(input)?;
                    }
                }
                _ => {}
            }
        }
        Ok(())
    }

    pub(super) fn validate_graph_pattern_frontier(
        &self,
        pattern: &ast::GraphPattern,
    ) -> Result<()> {
        let mut variables_with_cost: HashMap<String, bool> = HashMap::new();
        for path in &pattern.paths {
            if path.parenthesized && path.search_prefix.is_some() {
                return invalid(
                    path.span,
                    "Search prefix is not allowed inside a parenthesized path pattern",
                );
            }
            let in_cheapest = path
                .search_prefix
                .as_ref()
                .is_some_and(|prefix| prefix.kind == ast::GraphPathSearchPrefixKind::Cheapest);
            let info =
                self.validate_path_internal(path, &mut variables_with_cost, in_cheapest, 0)?;
            if info.min_node_count == 0 {
                return invalid(path.span, "Minimum node count of path pattern cannot be 0");
            }
            if in_cheapest && !info.has_edge_cost {
                return invalid(
                    path.span,
                    "CHEAPEST search prefix must include at least one edge cost expression",
                );
            }
        }

        for path in &pattern.paths {
            self.validate_path_resolution_gates(path, 0)?;
        }
        Ok(())
    }

    fn validate_path_internal(
        &self,
        path: &ast::GraphPathPattern,
        variables_with_cost: &mut HashMap<String, bool>,
        in_cheapest: bool,
        depth: usize,
    ) -> Result<PathInfo> {
        if depth >= MAX_EXPR_RESOLUTION_DEPTH || !self.stack.has_room() {
            return Err(crate::stack::out_of_stack_space_resolving());
        }

        let mut info = PathInfo::default();

        if matches!(path.factors.first(), Some(ast::GraphPathBase::Edge(_))) {
            info.min_node_count += 1;
        }
        let mut previous_was_edge = false;
        for factor in &path.factors {
            match factor {
                ast::GraphPathBase::Node(_) => {
                    info.min_node_count += 1;
                    previous_was_edge = false;
                }
                ast::GraphPathBase::Edge(edge) => {
                    if previous_was_edge {
                        info.min_node_count += 1;
                    }
                    previous_was_edge = true;
                    info.min_path_length += 1;
                    validate_edge_cost_declaration(edge, variables_with_cost, &mut info)?;
                }
                ast::GraphPathBase::Path(subpath) => {
                    previous_was_edge = false;
                    let child = self.validate_path_internal(
                        subpath,
                        variables_with_cost,
                        in_cheapest,
                        depth + 1,
                    )?;
                    info.min_node_count += child.min_node_count;
                    info.min_path_length += child.min_path_length;
                    info.child_is_quantified |= child.child_is_quantified;
                    info.has_edge_cost |= child.has_edge_cost;
                }
            }
        }
        if previous_was_edge {
            info.min_node_count += 1;
        }

        if let Some(quantifier) = &path.quantifier {
            if info.child_is_quantified {
                return invalid(path.span, "Nested quantifiers are not allowed");
            }
            if info.min_path_length == 0 {
                return invalid(
                    path.span,
                    "Minimum path length of a path-primary within a quantified path pattern \
                     cannot be 0",
                );
            }
            let bounds = quantifier_info(quantifier)?;
            if bounds.unbounded {
                return Err(Error::analysis_of(
                    AnalysisKind::FeatureNotEnabled,
                    Some(quantifier.span),
                    "Unbounded quantifier is not supported",
                ));
            }
            if bounds.lower_literal == Some(0) {
                info.min_node_count = 0;
                info.min_path_length = 0;
            }
            info.child_is_quantified = true;
        }

        if in_cheapest && path.quantifier.is_some() && !info.has_edge_cost {
            return invalid(
                path.span,
                "Quantified pattern in CHEAPEST must include at least one edge cost expression",
            );
        }
        Ok(info)
    }

    fn validate_path_resolution_gates(
        &self,
        path: &ast::GraphPathPattern,
        depth: usize,
    ) -> Result<()> {
        if depth >= MAX_EXPR_RESOLUTION_DEPTH || !self.stack.has_room() {
            return Err(crate::stack::out_of_stack_space_resolving());
        }
        if let Some(name) = &path.path_name
            && path.parenthesized
        {
            return invalid(name.span, "Path variables cannot be assigned on subpaths");
        }
        if path.path_mode.is_some() && path.search_prefix.is_some() {
            return invalid(
                path.span,
                "Path pattern with path mode and search prefix is not allowed",
            );
        }
        for factor in &path.factors {
            if let ast::GraphPathBase::Path(subpath) = factor {
                if let Some(prefix) = &subpath.search_prefix {
                    return invalid(
                        prefix.span,
                        "Path search prefix is not supported in a subpath",
                    );
                }
                self.validate_path_resolution_gates(subpath, depth + 1)?;
            }
        }
        Ok(())
    }
}

fn reject_a_redeclared_group_variable(
    working_names: &[NamedColumn],
    pattern_names: &[NamedColumn],
    span: Span,
) -> Result<()> {
    let redeclared = working_names.iter().find_map(|old| {
        pattern_names.iter().find(|new| {
            old.name.eq_ignore_ascii_case(&new.name)
                && is_graph_group_variable(&old.column.ty)
                && is_graph_group_variable(&new.column.ty)
        })
    });
    match redeclared {
        Some(redeclared) => Err(Error::invalid_clause(
            Some(span),
            format!("Group variable {} is multiply declared", redeclared.name),
        )),
        None => Ok(()),
    }
}

fn validate_edge_cost_declaration(
    edge: &ast::GraphEdgePattern,
    variables_with_cost: &mut HashMap<String, bool>,
    info: &mut PathInfo,
) -> Result<()> {
    let Some(filler) = &edge.filler else {
        return Ok(());
    };
    let Some(name) = &filler.name else {
        return Ok(());
    };
    let key = name.name.to_ascii_lowercase();
    let has_cost = filler.cost.is_some();
    if variables_with_cost.get(&key).copied() == Some(true) {
        return invalid(
            edge.span,
            format!(
                "Cannot multiply declare variable that previously defined a cost expression \
                 in the same path pattern: {}",
                name.name
            ),
        );
    }
    if has_cost {
        info.has_edge_cost = true;
        if variables_with_cost.contains_key(&key) {
            return invalid(
                edge.span,
                format!(
                    "Edge cost expression cannot be redefined for variable: {}",
                    name.name
                ),
            );
        }
    }
    variables_with_cost.entry(key).or_insert(has_cost);
    Ok(())
}

fn quantifier_info(quantifier: &ast::Quantifier) -> Result<QuantifierInfo> {
    use ast::{QuantifierKind as Kind, QuantifierSymbol as Symbol};

    let info = match &quantifier.kind {
        Kind::Symbol(Symbol::QuestionMark) => QuantifierInfo {
            lower_literal: Some(0),
            upper_literal: Some(1),
            unbounded: false,
        },
        Kind::Symbol(Symbol::Plus) => QuantifierInfo {
            lower_literal: Some(1),
            upper_literal: None,
            unbounded: true,
        },
        Kind::Symbol(Symbol::Star) => QuantifierInfo {
            lower_literal: Some(0),
            upper_literal: None,
            unbounded: true,
        },
        Kind::Fixed(bound) => {
            let value = literal_int(bound)?;
            QuantifierInfo {
                lower_literal: value,
                upper_literal: value,
                unbounded: false,
            }
        }
        Kind::Bounded { lower, upper } => QuantifierInfo {
            lower_literal: lower
                .bound
                .as_ref()
                .map(literal_int)
                .transpose()?
                .flatten()
                .or(Some(0)),
            upper_literal: upper.bound.as_ref().map(literal_int).transpose()?.flatten(),
            unbounded: upper.bound.is_none(),
        },
    };

    let bound_span = |upper_bound: bool| match &quantifier.kind {
        Kind::Fixed(bound) => bound.span(),
        Kind::Bounded { lower, upper } => {
            let written = if upper_bound { upper } else { lower };
            written.bound.as_ref().map_or(written.span, ast::Expr::span)
        }
        Kind::Symbol(_) => quantifier.span,
    };
    if info.upper_literal.is_some_and(|upper| upper <= 0) {
        return invalid(
            bound_span(true),
            "Value of upper bound must be greater than zero",
        );
    }
    if let (Some(lower), Some(upper)) = (info.lower_literal, info.upper_literal)
        && lower > upper
    {
        return invalid(
            bound_span(false),
            format!(
                "Invalid ast_lower_quantifier: lower bound cannot be greater than upper bound: \
                 {lower} > {upper}"
            ),
        );
    }
    Ok(info)
}

fn literal_int(expr: &ast::Expr) -> Result<Option<i64>> {
    let ast::Expr::IntLiteral { text, span } = expr.unparenthesized() else {
        return Ok(None);
    };
    parse_int_literal(text, false)
        .map(Some)
        .ok_or_else(|| invalid_int_literal(text, false, *span))
}

fn invalid<T>(span: Span, message: impl Into<String>) -> Result<T> {
    Err(Error::invalid_clause(Some(span), message))
}
