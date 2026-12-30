use std::sync::Arc;

use crate::ascii::AsciiCase as _;
use crate::ast;
use crate::catalog::PropertyGraph;
use crate::error::{Result, Span};
use crate::resolved as r;
use crate::types::Type;

use super::super::{
    Analyzer, HorizontalAggregationContext, NamedColumn, SharedNames, columns_of, shared_names,
};
use crate::analyzer::expr::literal::int_literal;

mod cost;
pub(super) mod element;
mod expression;
mod filter;
mod label;
mod path;

use filter::is_graph_group_variable;
use label::NamedLabels;

/// What the elements and the subpaths of a MATCH pattern resolve in.
#[derive(Clone, Copy)]
struct PatternContext<'a> {
    graph: &'a PropertyGraph,
    labels: &'a NamedLabels<'a>,
    /// The names of the operators before the MATCH.
    working_names: &'a [NamedColumn],
}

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

/// What every match of a path holds.
#[derive(Default)]
struct PathInfo {
    has_node: bool,
    has_edge: bool,
    is_quantified: bool,
    has_edge_cost: bool,
}

impl Analyzer<'_> {
    pub(super) fn resolve_graph_pattern(
        &mut self,
        pattern: &ast::GraphPattern,
        working_names: &[NamedColumn],
    ) -> Result<(Box<r::GraphPatternScan>, SharedNames)> {
        self.validate_graph_pattern(pattern)?;
        let graph = &*self.property_graph();
        let context = PatternContext {
            graph,
            labels: &NamedLabels::for_pattern(graph, pattern)?,
            working_names,
        };
        let mut input_scan_list = Vec::with_capacity(pattern.paths.len());
        let mut path_names = Vec::new();
        let mut selected = Vec::new();
        for path in &pattern.paths {
            let (scan, mut names) = self.resolve_top_level_graph_path(context, path)?;
            if let Some(prefix) = scan.search_prefix {
                let ends = [&scan.head.name, &scan.tail.name];
                selected.extend(names.iter().filter_map(|named| {
                    let is_inside = matches!(named.column.ty, Type::GraphElement(_))
                        && !ends.contains(&&named.name);
                    is_inside.then(|| (named.name.clone(), prefix, path.span))
                }));
            }
            path_names.append(&mut names);
            input_scan_list.push(r::Scan::GraphPath(scan));
        }

        let (declared_names, path_filter) = self.resolve_multiply_declared_graph_names(
            &path_names,
            None,
            pattern.span,
            "GraphPattern",
        )?;
        reject_redeclared_selected_variable(&path_names, &selected)?;
        let path_names = declared_names;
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
        let filters = filters.into_iter().flatten().collect();
        let filter_expr = self.conjunction(filters, pattern.span)?;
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
        context: PatternContext<'_>,
        path: &ast::GraphPathPattern,
    ) -> Result<(Box<r::GraphPathScan>, Vec<NamedColumn>)> {
        let resolved = self.resolve_graph_path(context, path)?;
        if resolved.0.cost_supertype.is_none() {
            return Ok(resolved);
        }
        // GoogleSQL resolves a path with edge costs again, which its column ids show.
        self.resolve_graph_path(context, path)
    }

    fn resolve_graph_path(
        &mut self,
        context: PatternContext<'_>,
        path: &ast::GraphPathPattern,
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
                input.push(self.bind_graph_node(context, None)?);
            }
            let bound = match factor {
                ast::GraphPathBase::Node(node) => self.bind_graph_node(context, Some(&node.filler)),
                ast::GraphPathBase::Edge(edge) => self.bind_graph_edge(context, edge),
                ast::GraphPathBase::Path(subpath) => {
                    let (scan, mut names) = self.resolve_graph_path(context, subpath)?;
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
            input.push(self.bind_graph_node(context, None)?);
        }
        self.finish_graph_path(context, path, input)
    }

    fn finish_graph_path(
        &mut self,
        context: PatternContext<'_>,
        path: &ast::GraphPathPattern,
        input: PathInput,
    ) -> Result<(Box<r::GraphPathScan>, Vec<NamedColumn>)> {
        let PathInput {
            scans: mut input_scan_list,
            mut names,
            element_columns,
        } = input;
        // A path is written or completed to begin and to end with a node.
        let endpoints = element_columns.first().zip(element_columns.last());
        let (mut head, mut tail) = endpoints
            .map(|(head, tail)| (head.clone(), tail.clone()))
            .expect("a graph path has a node");
        let path_column = path.path_name.as_ref().map(|path_name| {
            let named = self.bind_named_graph_path(context.graph, path_name, &input_scan_list);
            names.push(named.clone());
            named.column
        });
        let (mut names, multiply_declared_filter) = self.resolve_multiply_declared_graph_names(
            &names,
            None,
            path.span,
            "GraphPathPattern",
        )?;
        let where_filter = self.resolve_graph_where_clause(
            path.where_clause.as_deref(),
            &self.graph_pattern_filter_scope(&names, context.working_names),
            HorizontalAggregationContext::Allowed,
        )?;
        let filters = [multiply_declared_filter, where_filter];
        let filters = filters.into_iter().flatten().collect();
        let filter_expr = self.conjunction(filters, path.span)?;
        let cost_supertype = self.normalize_graph_path_costs(&mut input_scan_list)?;
        let mut column_list = element_columns;
        let mut group_variable_list = Vec::new();
        let quantifier = match path.quantifier.as_deref() {
            Some(quantifier) => {
                let (lower_bound, upper_bound) =
                    self.resolve_quantifier(quantifier, "graph quantifier")?;
                (names, group_variable_list) = self.quantify_graph_names(&names);
                head = self.graph_path_endpoint("$head", head.ty.clone());
                tail = self.graph_path_endpoint("$tail", tail.ty.clone());
                column_list = columns_of(&names);
                column_list.insert(0, head.clone());
                column_list.push(tail.clone());
                Some(r::GraphPathPatternQuantifier {
                    lower_bound,
                    upper_bound,
                })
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
                cost_supertype,
                column_list,
            }),
            names,
        ))
    }

    fn validate_graph_pattern(&self, pattern: &ast::GraphPattern) -> Result<()> {
        let mut named_edges = Vec::new();
        for path in &pattern.paths {
            if path.parenthesized && path.search_prefix.is_some() {
                reject!(
                    path.span,
                    "Search prefix is not allowed inside a parenthesized path pattern"
                );
            }
            let in_cheapest = path
                .search_prefix
                .as_ref()
                .is_some_and(|prefix| prefix.kind == ast::GraphPathSearchPrefixKind::Cheapest);
            let info = self.path_info(path, &mut named_edges, in_cheapest, 0)?;
            if !info.has_node {
                reject!(path.span, "Minimum node count of path pattern cannot be 0");
            }
            if in_cheapest && !info.has_edge_cost {
                reject!(
                    path.span,
                    "CHEAPEST search prefix must include at least one edge cost expression"
                );
            }
        }

        for path in &pattern.paths {
            self.validate_subpaths(path, 0)?;
        }
        Ok(())
    }

    /// Checks `path` and collects its `named_edges`.
    fn path_info<'p>(
        &self,
        path: &'p ast::GraphPathPattern,
        named_edges: &mut Vec<&'p ast::GraphElementPatternFiller>,
        in_cheapest: bool,
        depth: usize,
    ) -> Result<PathInfo> {
        if !self.recursion.has_room_at(depth) {
            return Err(crate::stack::out_of_stack_space_resolving());
        }

        let mut info = PathInfo::default();
        for factor in &path.factors {
            match factor {
                ast::GraphPathBase::Node(_) => info.has_node = true,
                ast::GraphPathBase::Edge(edge) => {
                    info.has_node = true;
                    info.has_edge = true;
                    info.has_edge_cost |= declares_edge_cost(edge, named_edges)?;
                }
                ast::GraphPathBase::Path(subpath) => {
                    let child = self.path_info(subpath, named_edges, in_cheapest, depth + 1)?;
                    info.has_node |= child.has_node;
                    info.has_edge |= child.has_edge;
                    info.is_quantified |= child.is_quantified;
                    info.has_edge_cost |= child.has_edge_cost;
                }
            }
        }

        if let Some(quantifier) = &path.quantifier {
            if info.is_quantified {
                reject!(path.span, "Nested quantifiers are not allowed");
            }
            if !info.has_edge {
                reject!(
                    path.span,
                    "Minimum path length of a path-primary within a quantified path pattern \
                     cannot be 0"
                );
            }
            if can_match_nothing(quantifier, self.src)? {
                info.has_node = false;
                info.has_edge = false;
            }
            info.is_quantified = true;
        }

        if in_cheapest && path.quantifier.is_some() && !info.has_edge_cost {
            reject!(
                path.span,
                "Quantified pattern in CHEAPEST must include at least one edge cost expression"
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
            reject!(name.span, "Path variables cannot be assigned on subpaths");
        }
        if path.path_mode.is_some() && path.search_prefix.is_some() {
            reject!(
                path.span,
                "Path pattern with path mode and search prefix is not allowed"
            );
        }
        for factor in &path.factors {
            if let ast::GraphPathBase::Path(subpath) = factor {
                if let Some(prefix) = &subpath.search_prefix {
                    reject!(
                        prefix.span,
                        "Path search prefix is not supported in a subpath"
                    );
                }
                self.validate_subpaths(subpath, depth + 1)?;
            }
        }
        Ok(())
    }
}

/// Rejects a variable of `names`, the variables of each path of a pattern, that is in `selected`,
/// between the ends of a path with a search prefix, and that another path declares too.
fn reject_redeclared_selected_variable(
    names: &[NamedColumn],
    selected: &[(Arc<str>, r::GraphPathSearchPrefix, Span)],
) -> Result<()> {
    for (index, named) in names.iter().enumerate() {
        let is_the_name = |name: &str| name.eq_ignore_case(&named.name);
        if let Some((name, prefix, path_span)) =
            selected.iter().find(|(name, ..)| is_the_name(name))
            && names[..index]
                .iter()
                .any(|earlier| is_the_name(&earlier.name))
        {
            reject!(
                *path_span,
                "Variable `{name}` is inside a path under a selection prefix (`{}`). It cannot be \
                 reused in other paths within the same MATCH statement, unless it is the endpoint \
                 node of such paths. Maybe use separated MATCHes for each path?",
                prefix.label()
            );
        }
    }
    Ok(())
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
        Some(redeclared) => Err(invalid!(
            span,
            "Group variable {} is multiply declared",
            redeclared.name
        )),
        None => Ok(()),
    }
}

/// Adds an edge with a name to `named_edges` and returns whether it has a cost. An edge without a
/// name has none for BigQuery, even if one is written.
fn declares_edge_cost<'p>(
    edge: &'p ast::GraphEdgePattern,
    named_edges: &mut Vec<&'p ast::GraphElementPatternFiller>,
) -> Result<bool> {
    let Some(filler) = &edge.filler else {
        return Ok(false);
    };
    let Some(name) = &filler.name else {
        return Ok(false);
    };
    let has_cost = filler.cost.is_some();
    let mut same_name = named_edges.iter().filter(|previous| {
        (previous.name.as_ref()).is_some_and(|previous| previous.name.eq_ignore_case(&name.name))
    });
    match same_name.next().map(|previous| previous.cost.is_some()) {
        Some(true) => reject!(
            edge.span,
            "Cannot multiply declare variable that previously defined a cost expression in the \
             same path pattern: {}",
            name.name
        ),
        Some(false) if has_cost => reject!(
            edge.span,
            "Edge cost expression cannot be redefined for variable: {}",
            name.name
        ),
        _ => {}
    }
    named_edges.push(filler);
    Ok(has_cost)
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
        reject!(quantifier.span, "Unbounded quantifier is not supported");
    };
    let upper_value = literal_int(upper, src)?;
    if upper_value.is_some_and(|value| value <= 0) {
        reject!(
            upper.span(),
            "Value of upper bound must be greater than zero"
        );
    }
    if let (Some(lower), Some(lower_value), Some(upper_value)) = (lower, lower_value, upper_value)
        && lower_value > upper_value
    {
        reject!(
            lower.span(),
            "Invalid ast_lower_quantifier: lower bound cannot be greater than upper bound: \
             {lower_value} > {upper_value}"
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
