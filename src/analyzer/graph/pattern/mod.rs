use crate::ascii::AsciiCase as _;
use crate::ascii::EqIgnoreCase as _;

use crate::ast;
use crate::catalog::PropertyGraph;
use crate::error::{Error, Result, Span};
use crate::hash::FastMap;
use crate::resolved as r;
use crate::types::{GraphElementKind, Type};

use super::super::{
    Analyzer, HorizontalAggregationContext, NamedColumn, SharedNames, columns_of, shared_names,
};
use crate::analyzer::expr::literal::int_literal;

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

impl Analyzer<'_> {
    pub(super) fn resolve_graph_pattern(
        &mut self,
        graph: &PropertyGraph,
        pattern: &ast::GraphPattern,
        working_names: &[NamedColumn],
    ) -> Result<(Box<r::GraphPatternScan>, SharedNames)> {
        self.validate_graph_pattern(pattern)?;
        let labels = label::NamedLabels::for_pattern(graph, pattern)?;
        let mut input_scan_list = Vec::with_capacity(pattern.paths.len());
        let mut path_names = Vec::new();
        for path in &pattern.paths {
            let (scan, mut names) =
                self.resolve_top_level_graph_path(graph, path, &labels, working_names)?;
            path_names.append(&mut names);
            input_scan_list.push(r::Scan::GraphPath(scan));
        }

        let (path_names, path_filter) = self.resolve_multiply_declared_graph_names(
            &path_names,
            0,
            pattern.span,
            "GraphPattern",
        )?;
        reject_redeclared_group_variable(working_names, &path_names, pattern.span)?;
        let (names, working_filter) =
            self.merge_reversed_multiply_declared_names(path_names, working_names, pattern.span)?;
        let names = shared_names(names);
        let where_filter = self.resolve_graph_where_clause(
            pattern.where_clause.as_deref(),
            &self.graph_scope(&names),
            HorizontalAggregationContext::Allowed,
        )?;
        let filters = [path_filter, working_filter, where_filter];
        let filter_expr = self.and_of_graph_filters(filters, pattern.span)?;
        let column_list = input_scan_list
            .iter()
            .flat_map(|scan| scan.column_list().iter().cloned())
            .collect();
        Ok((
            Box::new(r::GraphPatternScan {
                hint_list: Vec::new(),
                input_scan_list,
                filter_expr,
                input_scan: None,
                optional: false,
                column_list,
            }),
            names,
        ))
    }

    fn resolve_top_level_graph_path(
        &mut self,
        graph: &PropertyGraph,
        path: &ast::GraphPathPattern,
        labels: &label::NamedLabels<'_>,
        working_names: &[NamedColumn],
    ) -> Result<(Box<r::GraphPathScan>, Vec<NamedColumn>)> {
        let (scan, names) = self.resolve_graph_path(graph, path, labels, working_names)?;
        if scan.path_cost.is_none() {
            return Ok((scan, names));
        }
        // GoogleSQL resolves a path with edge costs again, which its column ids show.
        let (scan, names) = self.resolve_graph_path(graph, path, labels, working_names)?;
        Ok((scan, names))
    }

    fn resolve_graph_path(
        &mut self,
        graph: &PropertyGraph,
        path: &ast::GraphPathPattern,
        labels: &label::NamedLabels<'_>,
        working_names: &[NamedColumn],
    ) -> Result<(Box<r::GraphPathScan>, Vec<NamedColumn>)> {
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
                input.push(self.bind_anonymous_graph_node(graph)?);
            }
            let bound = match factor {
                ast::GraphPathBase::Node(node) => {
                    self.bind_graph_node(graph, Some(&node.filler), labels, working_names)
                }
                ast::GraphPathBase::Edge(edge) => {
                    self.bind_graph_edge(graph, edge, labels, working_names)
                }
                ast::GraphPathBase::Path(subpath) => {
                    let (scan, mut names) =
                        self.resolve_graph_path(graph, subpath, labels, working_names)?;
                    input.element_columns.extend(
                        scan.column_list
                            .iter()
                            .filter(|column| !matches!(column.ty, Type::GraphPath(_)))
                            .cloned(),
                    );
                    input.names.append(&mut names);
                    input.scans.push(r::Scan::GraphPath(scan));
                    previous_was_edge = false;
                    continue;
                }
            }?;
            input.push(bound);
            previous_was_edge = matches!(factor, ast::GraphPathBase::Edge(_));
        }
        if previous_was_edge {
            input.push(self.bind_anonymous_graph_node(graph)?);
        }
        self.finish_graph_path(graph, path, working_names, input)
    }

    fn finish_graph_path(
        &mut self,
        graph: &PropertyGraph,
        path: &ast::GraphPathPattern,
        working_names: &[NamedColumn],
        input: PathInput,
    ) -> Result<(Box<r::GraphPathScan>, Vec<NamedColumn>)> {
        let PathInput {
            scans: mut input_scan_list,
            mut names,
            element_columns,
        } = input;
        let is_node = |column: &&r::ResolvedColumn| matches!(&column.ty, Type::GraphElement(element) if element.kind == GraphElementKind::Node);
        let mut head = element_columns
            .iter()
            .find(is_node)
            .expect("validated graph path has a head node")
            .clone();
        let mut tail = element_columns
            .iter()
            .rfind(is_node)
            .expect("validated graph path has a tail node")
            .clone();
        let path_column = path.path_name.as_ref().map(|path_name| {
            let named = self.bind_named_graph_path(graph, path_name, &element_columns);
            names.push(named.clone());
            named.column
        });
        let (mut names, multiply_declared_filter) =
            self.resolve_multiply_declared_graph_names(&names, 0, path.span, "GraphPathPattern")?;
        let where_filter = self.resolve_graph_where_clause(
            path.where_clause.as_deref(),
            &self.graph_pattern_filter_scope(&names, working_names),
            HorizontalAggregationContext::Allowed,
        )?;
        let filter_expr =
            self.and_of_graph_filters([multiply_declared_filter, where_filter], path.span)?;
        let path_cost = self.normalize_graph_path_costs(&mut input_scan_list, path.span)?;
        let mut column_list = element_columns;
        let mut group_variable_list = Vec::new();
        let quantifier = match path.quantifier.as_deref() {
            Some(quantifier) => {
                let quantifier = self.resolve_graph_path_quantifier(quantifier)?;
                (names, group_variable_list) = self.quantify_graph_names(&names);
                head = self.graph_path_endpoint("$head", head.ty.clone());
                tail = self.graph_path_endpoint("$tail", tail.ty.clone());
                column_list = columns_of(&names);
                column_list.insert(0, head.clone());
                column_list.push(tail.clone());
                Some(quantifier)
            }
            None => None,
        };
        column_list.extend(path_column.clone());
        let path_mode = self.resolve_graph_path_mode(path.path_mode.as_ref());
        let search_prefix = self.resolve_graph_path_search_prefix(path.search_prefix.as_deref())?;
        let path_hint_list = self.resolve_hint(path.hint.as_deref())?;
        Ok((
            Box::new(r::GraphPathScan {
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
            }),
            names,
        ))
    }

    pub(super) fn validate_graph_table_patterns(&self, body: &ast::GraphTableBody) -> Result<()> {
        match body {
            ast::GraphTableBody::Match { match_op, .. } => {
                self.validate_graph_pattern(&match_op.pattern)
            }
            ast::GraphTableBody::Block(ops) => self.validate_gql_patterns(ops),
        }
    }

    pub(super) fn validate_gql_patterns(&self, ops: &ast::GqlOperatorList) -> Result<()> {
        for op in ops {
            match op {
                ast::GqlOperator::Match(match_op) => {
                    self.validate_graph_pattern(&match_op.pattern)?;
                }
                ast::GqlOperator::List(nested) => {
                    self.validate_gql_patterns(nested)?;
                }
                ast::GqlOperator::SetOperation(set) => {
                    for input in &set.inputs {
                        self.validate_gql_patterns(input)?;
                    }
                }
                _ => {}
            }
        }
        Ok(())
    }

    pub(super) fn validate_graph_pattern(&self, pattern: &ast::GraphPattern) -> Result<()> {
        let mut variables_with_cost: FastMap<String, bool> = FastMap::default();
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
            let info = self.path_info(path, &mut variables_with_cost, in_cheapest, 0)?;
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
            self.validate_subpaths(path, 0)?;
        }
        Ok(())
    }

    fn path_info(
        &self,
        path: &ast::GraphPathPattern,
        variables_with_cost: &mut FastMap<String, bool>,
        in_cheapest: bool,
        depth: usize,
    ) -> Result<PathInfo> {
        if !self.recursion.has_room_at(depth) {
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
                    let child =
                        self.path_info(subpath, variables_with_cost, in_cheapest, depth + 1)?;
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
            if can_match_nothing(quantifier, self.src)? {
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

    fn validate_subpaths(&self, path: &ast::GraphPathPattern, depth: usize) -> Result<()> {
        if !self.recursion.has_room_at(depth) {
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
                self.validate_subpaths(subpath, depth + 1)?;
            }
        }
        Ok(())
    }
}

fn reject_redeclared_group_variable(
    working_names: &[NamedColumn],
    pattern_names: &[NamedColumn],
    span: Span,
) -> Result<()> {
    let redeclared = working_names.iter().find_map(|old| {
        pattern_names.iter().find(|new| {
            old.name.eq_ignore_case(&new.name)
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
    variables_with_cost: &mut FastMap<String, bool>,
    info: &mut PathInfo,
) -> Result<()> {
    let Some(filler) = &edge.filler else {
        return Ok(());
    };
    let Some(name) = &filler.name else {
        return Ok(());
    };
    let key = name.name.to_lower();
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

/// Checks a quantifier's literal bounds, and returns whether zero repetitions satisfy it.
fn can_match_nothing(quantifier: &ast::Quantifier, src: &str) -> Result<bool> {
    use ast::{QuantifierKind as Kind, QuantifierSymbol as Symbol};

    let (lower, upper) = match &quantifier.kind {
        Kind::Symbol {
            symbol: Symbol::QuestionMark,
        } => return Ok(true),
        Kind::Symbol {
            symbol: Symbol::Plus | Symbol::Star,
        } => (None, None),
        Kind::Fixed(bound) => (Some(bound), Some(bound)),
        Kind::Bounded { lower, upper } => (lower.bound.as_ref(), upper.bound.as_ref()),
    };
    let lower_value = lower
        .map(|bound| literal_int(bound, src))
        .transpose()?
        .flatten();
    let Some(upper) = upper else {
        return Err(Error::feature_not_enabled(
            Some(quantifier.span),
            "Unbounded quantifier is not supported",
        ));
    };
    let upper_value = literal_int(upper, src)?;
    if upper_value.is_some_and(|value| value <= 0) {
        return invalid(
            upper.span(),
            "Value of upper bound must be greater than zero",
        );
    }
    if let (Some(lower), Some(lower_value), Some(upper_value)) = (lower, lower_value, upper_value)
        && lower_value > upper_value
    {
        return invalid(
            lower.span(),
            format!(
                "Invalid ast_lower_quantifier: lower bound cannot be greater than upper bound: \
                 {lower_value} > {upper_value}"
            ),
        );
    }
    Ok(matches!(quantifier.kind, Kind::Bounded { .. }) && lower_value.unwrap_or(0) == 0)
}

fn literal_int(expr: &ast::Expr, src: &str) -> Result<Option<i64>> {
    let ast::Expr::IntLiteral { value, span } = expr.unparenthesized() else {
        return Ok(None);
    };
    int_literal(*value, span.text(src), false, *span).map(Some)
}

fn invalid<T>(span: Span, message: impl Into<String>) -> Result<T> {
    Err(Error::invalid_clause(Some(span), message))
}
