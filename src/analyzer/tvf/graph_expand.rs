use super::*;
use crate::analyzer::aggregate::measured_field;
use crate::catalog::{GraphElementTable, GraphNodeTableReference, PropertyGraph};
use crate::function::{BuiltinFunction, Function};
use crate::resolved::visit::{NodeMut, Visitable as _, VisitableMut as _};
use crate::stable_sort;
use crate::types::{MeasureDefinition, MeasureType, StructField};
use std::borrow::Cow;
use std::iter;

pub(super) const SQL_NAME: &str = "GRAPH_EXPAND";
const ROOT_NAMES_LISTED: usize = 3;

impl Analyzer<'_> {
    pub(super) fn resolve_graph_expand(
        &mut self,
        tvf: &ast::Tvf,
        scope: &Scope,
        input: Option<(r::Scan, SharedNames)>,
    ) -> Result<ResolvedTvfCall> {
        if !(1..=3).contains(&tvf.args.len()) {
            reject!(
                tvf.span,
                "GRAPH_EXPAND requires 1 to 3 arguments: the property graph reference, and the \
                 optional start_node and flatten_results arguments."
            );
        }
        let graph = match self.constant_string_argument(tvf)? {
            Some(name) => Some(self.graph_named_by(&name, tvf.args[0].span)?),
            None => None,
        };
        let arguments = self.resolve_tvf_arguments(tvf, scope, &declared(), SQL_NAME, input)?;
        let [reference, start_node, flatten_results] = &arguments[..] else {
            unreachable!("matching the signature fills each of its arguments")
        };
        let expand = || {
            literal_argument(reference, "property_graph", "STRING")?;
            let graph = graph.as_deref().expect("a literal names a graph");
            let start_node = match literal_argument(start_node, "start_node", "STRING")? {
                r::Value::String(name) => Some(name.as_str()),
                _ => None,
            };
            let flatten_results = literal_argument(flatten_results, "flatten_results", "BOOL")?;
            expand_graph(graph, start_node, *flatten_results != r::Value::Bool(false))
        };
        let (result_schema, expansion) = expand()
            .map_err(|error| invalid_tvf(tvf, SQL_NAME, AnalysisKind::CatalogFailure, error))?;
        Ok(ResolvedTvfCall {
            identity: r::TableValuedFunctionIdentity::GraphExpand(expansion),
            arguments,
            result_schema,
        })
    }

    fn graph_named_by(&self, name: &str, span: Span) -> Result<Arc<PropertyGraph>> {
        let path: Vec<&str> = name.split('.').filter(|part| !part.is_empty()).collect();
        if path.is_empty() {
            reject!("property_graph name cannot be empty");
        }
        self.property_graph_named(&path, Some(span))
    }
}

pub(super) fn declared() -> Vec<TableValuedFunctionArgument> {
    use crate::catalog::TableValuedFunctionArgument as Argument;
    vec![
        Argument::positional(Type::String),
        Argument::scalar("start_node", Type::String)
            .optional(Some(r::Value::Null))
            .named_only(),
        Argument::scalar("flatten_results", Type::Bool)
            .optional(Some(r::Value::Null))
            .named_only(),
    ]
}

fn literal_argument<'a>(
    argument: &'a r::TvfArgument,
    name: &str,
    ty: &str,
) -> Result<&'a r::Value> {
    match argument.as_expr() {
        Some(r::Expr::Literal { value, .. }) => Ok(value),
        _ => reject!("The '{name}' argument in GRAPH_EXPAND TVF must be a {ty} literal."),
    }
}

fn expand_graph(
    graph: &PropertyGraph,
    start_node: Option<&str>,
    flatten_results: bool,
) -> Result<(Vec<Column>, r::GraphExpandCall)> {
    let node_tables = &graph.node_tables;
    let valid_edges: Vec<DirectedEdge<'_>> = graph
        .edge_tables
        .iter()
        .filter_map(DirectedEdge::of)
        .collect();
    let root = expansion_root(node_tables, &valid_edges, start_node)?;
    let mut walk = Walk::default();
    if let Some(repeated) = walk.follow(root, &valid_edges) {
        reject!(
            "The subgraph reachable from start node '{}' contains a cycle involving node \
             '{}'. This structure is not supported.",
            root.name,
            repeated.name,
        );
    }
    if start_node.is_none() && walk.reached.len() != node_tables.len() {
        reject!(
            "The graph must be connected, but it appears to be disconnected. Please specify a \
             starting node."
        );
    }
    let has_result_column = walk
        .reached
        .iter()
        .any(|node| !node.property_definitions.is_empty())
        || walk
            .followed
            .iter()
            .any(|followed| edge_has_result_columns(followed.edge));
    if !has_result_column {
        reject!(
            "No columns are selected. Please ensure at least one property is defined on a node or \
             edge table."
        );
    }
    let edges = walk.edges_to_join()?;
    // SHORTCUT: flatten_results => FALSE over a join publishes each joined table as one
    // ROW-typed column, which can be read by field but neither selected nor passed to a
    // function. Replace this rejection with a ROW type in `Type`.
    if !flatten_results && !edges.is_empty() {
        return Err(static_schema_gap(
            "flatten_results => FALSE over a join answers a ROW-typed column, which has no \
             resolved type yet",
        ));
    }
    let mut columns = ResultColumns {
        flatten_results,
        schema: Vec::new(),
    };
    let values = columns.add_element(root, &root.name)?;
    let mut joins = Vec::with_capacity(edges.len());
    for (from, followed) in edges {
        let (edge, to) = (followed.edge, followed.to);
        let read_edge = if followed.is_the_row_it_starts_from() {
            None
        } else {
            Some(r::GraphExpandEdge {
                table: Arc::clone(edge),
                values: if edge_has_result_columns(edge) {
                    columns.add_element(&edge.element, &edge.element.name)?
                } else {
                    Vec::new()
                },
                keys: join_keys(&edge.element, followed.from)?,
            })
        };
        let row_of_the_edge = match read_edge {
            None => &followed.from.node_table,
            Some(_) => &edge.element,
        };
        let prefix = if walk.is_reached_twice(&to.node_table) {
            Cow::Owned(format!("{}_{}", edge.element.name, to.node_table.name))
        } else {
            Cow::Borrowed(to.node_table.name.as_str())
        };
        joins.push(r::GraphExpandJoin {
            from,
            edge: read_edge,
            node_table: Arc::clone(&to.node_table),
            values: columns.add_element(&to.node_table, &prefix)?,
            keys: join_keys(row_of_the_edge, to)?,
        });
    }
    let call = r::GraphExpandCall {
        node_table: Arc::clone(root),
        values,
        joins,
    };
    Ok((columns.schema, call))
}

fn expansion_root<'g>(
    node_tables: &'g [Arc<GraphElementTable>],
    valid_edges: &[DirectedEdge<'_>],
    start_node: Option<&str>,
) -> Result<&'g Arc<GraphElementTable>> {
    let roots: Vec<&Arc<GraphElementTable>> = node_tables
        .iter()
        .filter(|node| {
            !valid_edges
                .iter()
                .any(|edge| Arc::ptr_eq(&edge.to.node_table, node))
        })
        .collect();
    if roots.is_empty() && !node_tables.is_empty() {
        reject!(
            "Cycle detected in graph relationships. The semantic view requires an acyclic graph."
        );
    }
    if let Some(start_node) = start_node {
        return node_tables
            .iter()
            .find(|node| folded(&node.name) == folded(start_node))
            .ok_or_else(|| {
                invalid!(
                    "The provided start_node '{start_node}' does not exist or is not a valid node \
                     in the graph."
                )
            });
    }
    match roots[..] {
        [] => Err(static_schema_gap("the catalog graph has no node table")),
        [only] => Ok(only),
        _ => {
            let mut names: Vec<&str> = roots.iter().map(|root| root.name.as_str()).collect();
            stable_sort::sort_by(&mut names, Ord::cmp);
            let count = names.len();
            let mut found = names[..count.min(ROOT_NAMES_LISTED)].join(", ");
            if count > ROOT_NAMES_LISTED {
                found.push_str(", ...");
            }
            reject!(
                "The graph has multiple root node tables ({count}), but no start_node was \
                 provided. Please specify a start_node. Root node tables found: {found}."
            )
        }
    }
}

/// An edge table, followed from the many side of its relationship to the one side.
#[derive(Clone, Copy)]
struct DirectedEdge<'g> {
    edge: &'g Arc<GraphEdgeTable>,
    from: &'g GraphNodeTableReference,
    to: &'g GraphNodeTableReference,
}

impl<'g> DirectedEdge<'g> {
    fn of(edge: &'g Arc<GraphEdgeTable>) -> Option<Self> {
        let (source, destination) = (&edge.source, &edge.destination);
        let is_of_the_edge_table = |end| is_of_the_edge_table(edge, end);
        let (from, to) = match (
            is_of_the_edge_table(source),
            is_of_the_edge_table(destination),
        ) {
            (true, false) => (source, destination),
            (false, true) => (destination, source),
            (true, true) | (false, false) => Self::ends_by_key(edge)?,
        };
        references_node_key(to).then_some(Self { edge, from, to })
    }

    /// The end that the key of the edge names one node of, and the other end.
    fn ends_by_key(
        edge: &'g GraphEdgeTable,
    ) -> Option<(&'g GraphNodeTableReference, &'g GraphNodeTableReference)> {
        let (source, destination) = (&edge.source, &edge.destination);
        let key = &edge.element.key_columns;
        let (from, to) = if same_columns(key, &source.edge_columns) {
            (source, destination)
        } else if same_columns(key, &destination.edge_columns)
            && !Arc::ptr_eq(&source.node_table, &destination.node_table)
        {
            (destination, source)
        } else {
            return None;
        };
        references_node_key(from).then_some((from, to))
    }

    /// Whether each row that the edge starts from is taken for the edge itself, so that no table
    /// is joined to itself.
    fn is_the_row_it_starts_from(&self) -> bool {
        is_of_the_edge_table(self.edge, self.from) && !edge_has_result_columns(self.edge)
    }
}

#[derive(Default)]
struct Walk<'g> {
    path: Vec<&'g Arc<GraphElementTable>>,
    reached: Vec<&'g Arc<GraphElementTable>>,
    followed: Vec<DirectedEdge<'g>>,
}

impl<'g> Walk<'g> {
    fn follow(
        &mut self,
        node: &'g Arc<GraphElementTable>,
        valid_edges: &[DirectedEdge<'g>],
    ) -> Option<&'g Arc<GraphElementTable>> {
        if self.path.iter().any(|seen| Arc::ptr_eq(seen, node)) {
            return Some(node);
        }
        if self.reached.iter().any(|seen| Arc::ptr_eq(seen, node)) {
            return None;
        }
        self.reached.push(node);
        self.path.push(node);
        for edge in valid_edges {
            if Arc::ptr_eq(&edge.from.node_table, node) {
                self.followed.push(*edge);
                if let Some(repeated) = self.follow(&edge.to.node_table, valid_edges) {
                    return Some(repeated);
                }
            }
        }
        self.path.pop();
        None
    }

    fn is_reached_twice(&self, node: &Arc<GraphElementTable>) -> bool {
        let leading_there = |edge: &&DirectedEdge<'_>| Arc::ptr_eq(&edge.to.node_table, node);
        self.followed.iter().filter(leading_there).nth(1).is_some()
    }

    /// The followed edges in the order of their joins, those near the root first, each with the
    /// position of the one that leads to its start.
    fn edges_to_join(&self) -> Result<Vec<(Option<usize>, DirectedEdge<'g>)>> {
        let starting_at = |node: &'g Arc<GraphElementTable>| {
            let edges = self.followed.iter().copied();
            edges.filter(move |edge| Arc::ptr_eq(&edge.from.node_table, node))
        };
        let shared = |edge: &DirectedEdge<'g>| self.is_reached_twice(&edge.to.node_table);
        let leads_on = |edge: &DirectedEdge<'g>| starting_at(&edge.to.node_table).next().is_some();
        // SHORTCUT: BigQuery's names of the tables behind one that several edges lead to are not
        // measured, nor is the order of such edges from tables at different distances from the
        // root. Replace both rejections with what it answers.
        if self
            .followed
            .iter()
            .any(|edge| shared(edge) && leads_on(edge))
        {
            return Err(static_schema_gap(
                "several edges lead to a node table that another edge starts from, and how the \
                 columns behind it are named is not measured",
            ));
        }
        let mut edges: Vec<_> = starting_at(self.reached[0])
            .map(|edge| (None, edge))
            .collect();
        let mut next = 0;
        while let Some((_, edge)) = edges.get(next) {
            let behind = starting_at(&edge.to.node_table).map(|edge| (Some(next), edge));
            edges.extend(behind);
            next += 1;
        }
        let distance = |from: Option<usize>| iter::successors(from, |edge| edges[*edge].0).count();
        let is_uneven = |(from, edge): &(Option<usize>, DirectedEdge<'g>)| {
            edges.iter().any(|(other_from, other)| {
                Arc::ptr_eq(&edge.to.node_table, &other.to.node_table)
                    && distance(*from) != distance(*other_from)
            })
        };
        if edges.iter().any(is_uneven) {
            return Err(static_schema_gap(
                "edges from tables at different distances lead to one node table, and the order \
                 of the columns is not measured",
            ));
        }
        Ok(edges)
    }
}

/// The columns of the expansion's result.
struct ResultColumns {
    flatten_results: bool,
    schema: Vec<Column>,
}

impl ResultColumns {
    /// Adds what `element` publishes, under names that begin with `prefix` in a flat result.
    fn add_element(
        &mut self,
        element: &GraphElementTable,
        prefix: &str,
    ) -> Result<Vec<r::GraphExpandValue>> {
        use r::GraphExpandValue as Value;
        let mut definitions: Vec<&GraphPropertyDefinition> =
            element.property_definitions.iter().collect();
        stable_sort::sort_by(&mut definitions, |left, right| {
            left.declaration.name.cmp(&right.declaration.name)
        });
        let mut values = Vec::with_capacity(definitions.len());
        for definition in &definitions {
            let declaration = &definition.declaration;
            let (value, ty) = match &definition.value {
                GraphPropertyValue::Measure(expr) => {
                    let (fields, ty) = measure_value(element, expr)?;
                    (Value::Measure(fields), Type::Measure(ty.into()))
                }
                value => (Value::Property(value.clone()), declaration.ty.clone()),
            };
            values.push(value);
            self.add_column(prefix, &declaration.name, &ty)?;
        }
        let columns = &element.input_table.columns;
        for key in &element.key_columns {
            let column = columns
                .get(*key)
                .ok_or_else(|| static_schema_gap("a key names no input column"))?;
            if !definitions
                .iter()
                .any(|definition| definition.declaration.name.eq_ignore_case(&column.name))
            {
                values.push(Value::Property(GraphPropertyValue::InputColumn(*key)));
                self.add_column(prefix, &column.name, &column.ty)?;
            }
        }
        Ok(values)
    }

    fn add_column(&mut self, prefix: &str, name: &str, ty: &Type) -> Result<()> {
        let name = if self.flatten_results {
            format!("{prefix}_{name}")
        } else {
            name.to_owned()
        };
        if self.flatten_results
            && let Some(earlier) = self
                .schema
                .iter()
                .find(|column| folded(&column.name) == folded(&name))
        {
            reject!(
                "Duplicate column alias '{name}' generated by semantic graph. It conflicts \
                 with '{}'. Please use a different property alias to avoid duplication.",
                earlier.name,
            );
        }
        self.schema.push(Column::new(name, ty.clone()));
        Ok(())
    }
}

/// The fields of the values of a measure of `element`, and its type.
fn measure_value(
    element: &GraphElementTable,
    expr: &r::Expr,
) -> Result<(Vec<GraphPropertyValue>, MeasureType)> {
    let expr = without_other_measures(element, expr)?;
    let mut fields = Vec::new();
    let mut types = Vec::new();
    for key in &element.key_columns {
        let column = (element.input_table.columns.get(*key))
            .ok_or_else(|| static_schema_gap("a key names no input column"))?;
        fields.push(GraphPropertyValue::InputColumn(*key));
        types.push(StructField::named(&*column.name, column.ty.clone()));
    }
    let key_len = fields.len();
    for node in expr.descendants() {
        let Some(r::Expr::CatalogColumnRef { name, ty }) = node.as_expr() else {
            continue;
        };
        if measured_field(&types, key_len, name).is_none() {
            fields.push(property_value(element, name)?.clone());
            types.push(StructField::named(&**name, ty.clone()));
        }
    }
    let definition = MeasureDefinition {
        value_type: Type::Struct(types.into()),
        key_len,
        expr,
    };
    Ok((fields, MeasureType::defined_by(definition)))
}

/// `expr`, of a measure of `element`, with each `AGG` of another measure replaced by the
/// definition of that one.
fn without_other_measures(element: &GraphElementTable, expr: &r::Expr) -> Result<r::Expr> {
    let mut expanded = expr.clone();
    let mut outcome = Ok(());
    expanded.for_each_node_mut(|node| {
        let NodeMut::Expr(expr) = node else { return };
        let Some(name) = other_measure(expr) else {
            return;
        };
        let definition = property_value(element, &name).and_then(|value| match value {
            GraphPropertyValue::Measure(other) => without_other_measures(element, other),
            _ => Err(static_schema_gap("a measure aggregates no measure")),
        });
        match definition {
            Ok(definition) => **expr = definition,
            Err(error) => outcome = Err(error),
        }
    });
    outcome.map(|()| expanded)
}

/// The measure that `expr` is an `AGG` of, in the definition of a measure.
fn other_measure(expr: &r::Expr) -> Option<Arc<str>> {
    let call = expr.as_aggregate_call()?;
    match &call.args[..] {
        [r::Expr::CatalogColumnRef { name, .. }]
            if call.function == Function::Builtin(BuiltinFunction::Agg) =>
        {
            Some(Arc::clone(name))
        }
        _ => None,
    }
}

fn property_value<'a>(
    element: &'a GraphElementTable,
    name: &str,
) -> Result<&'a GraphPropertyValue> {
    let mut definitions = element.property_definitions.iter();
    (definitions.find(|property| property.declaration.name.eq_ignore_case(name)))
        .map(|property| &property.value)
        .ok_or_else(|| static_schema_gap("a measure reads no property of its element"))
}

fn folded(name: &str) -> String {
    name.to_lowercase()
}

fn is_of_the_edge_table(edge: &GraphEdgeTable, end: &GraphNodeTableReference) -> bool {
    Arc::ptr_eq(&edge.element.input_table, &end.node_table.input_table)
}

fn references_node_key(reference: &GraphNodeTableReference) -> bool {
    same_columns(&reference.node_columns, &reference.node_table.key_columns)
}

fn same_columns(left: &[usize], right: &[usize]) -> bool {
    left.iter().all(|column| right.contains(column))
        && right.iter().all(|column| left.contains(column))
}

fn edge_has_result_columns(edge: &GraphEdgeTable) -> bool {
    let columns = &edge.element.input_table.columns;
    let is_an_endpoint_column = |definition: &GraphPropertyDefinition| {
        let GraphPropertyValue::InputColumn(input_column) = &definition.value else {
            return false;
        };
        (edge.source.edge_columns.contains(input_column)
            || edge.destination.edge_columns.contains(input_column))
            && columns
                .get(*input_column)
                .is_some_and(|column| column.name.eq_ignore_case(&definition.declaration.name))
    };
    !edge
        .element
        .property_definitions
        .iter()
        .all(is_an_endpoint_column)
}

/// The equalities of a node and an edge, which `edge` has the row of.
fn join_keys(
    edge: &GraphElementTable,
    reference: &GraphNodeTableReference,
) -> Result<Vec<r::GraphExpandJoinKey>> {
    let node = &reference.node_table;
    reference
        .node_columns
        .iter()
        .zip(&reference.edge_columns)
        .map(|(node_column, edge_column)| {
            let node_side = read_by_name(node, *node_column)?;
            let edge_side = read_by_name(edge, *edge_column)?;
            // SHORTCUT: a property that renames a join column to another type answers an
            // internal error in BigQuery, which settles nothing. Replace this rejection once the
            // service answers such a join.
            if (node_side.renamed || edge_side.renamed) && !node_side.ty.equals(&edge_side.ty) {
                return Err(static_schema_gap(
                    "a property renames a join column to another type, and what that join answers \
                     is not measured",
                ));
            }
            Ok(r::GraphExpandJoinKey {
                node: node_side.value,
                edge: edge_side.value,
            })
        })
        .collect()
}

struct JoinSide {
    value: GraphPropertyValue,
    ty: Type,
    renamed: bool,
}

fn read_by_name(element: &GraphElementTable, column: usize) -> Result<JoinSide> {
    let input = element
        .input_table
        .columns
        .get(column)
        .ok_or_else(|| static_schema_gap("a join names no input column"))?;
    let defined = element
        .property_definitions
        .iter()
        .find(|definition| definition.declaration.name.eq_ignore_case(&input.name));
    Ok(match defined {
        Some(definition) => JoinSide {
            value: definition.value.clone(),
            ty: definition.declaration.ty.clone(),
            renamed: definition.value != GraphPropertyValue::InputColumn(column),
        },
        None => JoinSide {
            value: GraphPropertyValue::InputColumn(column),
            ty: input.ty.clone(),
            renamed: false,
        },
    })
}

fn static_schema_gap(reason: &str) -> Error {
    Error::unsupported(format!(
        "GRAPH_EXPAND is not implemented for this graph: {reason}"
    ))
}
