use super::*;
use crate::catalog::{InstalledGraphElementTable, InstalledGraphNodeTableReference, PropertyGraph};

const SQL_NAME: &str = "GRAPH_EXPAND";
const START_NODE_SLOT: usize = 1;
const FLATTEN_RESULTS_SLOT: usize = 2;
const ROOT_NAMES_LISTED: usize = 3;

impl Analyzer<'_> {
    pub(super) fn resolve_graph_expand(
        &mut self,
        tvf: &ast::Tvf,
        scope: &Scope,
        is_pipe_call: bool,
    ) -> Result<(r::GraphExpandCall, BoundArguments)> {
        if !(1..=3).contains(&tvf.args.len()) {
            return Err(Error::no_matching_signature(
                Some(tvf.span),
                "GRAPH_EXPAND requires 1 to 3 arguments: the property graph reference, and the \
                 optional start_node and flatten_results arguments.",
            ));
        }
        let mut signature = graph_expand_signature();
        let written: Vec<_> = tvf.args.iter().map(written_argument_name).collect();
        let mut resolutions = Vec::with_capacity(tvf.args.len());
        let mut graph = None;
        for (at, argument) in tvf.args.iter().enumerate() {
            if at > 0
                && let Some(entry) = written[at]
                && declared_tvf_slot(&signature.arguments, entry.name).is_none()
            {
                return Err(not_found_in_signature(SQL_NAME, entry));
            }
            let mut resolution = self.resolve_tvf_argument(
                argument,
                scope,
                ArgumentSlot::Scalar,
                SQL_NAME,
                at,
                None,
            )?;
            resolution.span = Some(argument.span);
            if at == 0
                && let Some(reference) = resolution.argument.as_expr()
            {
                if written[at].is_some() || !is_a_written_string_reference(reference) {
                    return Err(Error::invalid_clause_argument(
                        resolution.span,
                        "Unexpected TVF argument type found, expecting literal, query parameter, \
                         or variable of type STRING",
                    ));
                }
                graph = self.graph_named_by(tvf, reference)?;
                if is_pipe_call {
                    return Err(pipe_call_without_a_table_argument(
                        tvf, SQL_NAME, &signature,
                    ));
                }
            }
            resolutions.push(resolution);
        }
        if resolutions
            .iter()
            .any(|resolution| resolution.argument.as_expr().is_none())
        {
            return Err(Error::unsupported(NON_SCALAR_GRAPH_EXPAND_ARGUMENT));
        }
        if let Some(error) = duplicate_or_trailing_positional(SQL_NAME, &written) {
            return Err(error);
        }
        let path = super::super::name_strs(&tvf.name);
        let call_site = WrittenCall {
            tvf,
            path: &path,
            sql_name: SQL_NAME,
            implicit_index: None,
            written: &written,
        };
        let (_, resolutions) = match_signatures(
            &call_site,
            std::slice::from_ref(&signature),
            resolutions,
            OmittedArguments::KeepEverySlot,
        )?;
        let Some(graph) = graph else {
            return Err(graph_expand_invalid_graph(
                tvf,
                "The 'property_graph' argument in GRAPH_EXPAND TVF must be a STRING literal.",
            ));
        };
        let start_node =
            written_literal(tvf, &resolutions[START_NODE_SLOT], "start_node", "STRING")?;
        let flatten_results = written_literal(
            tvf,
            &resolutions[FLATTEN_RESULTS_SLOT],
            "flatten_results",
            "BOOL",
        )?;
        let start_node = start_node.map(|value| match value {
            r::Value::String(name) => name.as_str(),
            _ => unreachable!("signature matching admits only a STRING start_node"),
        });
        let flatten_results = flatten_results.is_none_or(|value| match value {
            r::Value::Bool(flatten) => *flatten,
            _ => unreachable!("signature matching admits only a BOOL flatten_results"),
        });
        let (result_schema, call) = expand_graph(tvf, &*graph, start_node, flatten_results)?;
        signature.result = TableValuedFunctionResult::RelationWithSchema(result_schema);
        let (concrete, arguments) = self.materialize_tvf_arguments(tvf, &signature, resolutions)?;
        Ok((
            call,
            BoundArguments {
                signature,
                concrete,
                arguments,
                implicit_index: None,
            },
        ))
    }

    fn graph_named_by(
        &self,
        tvf: &ast::Tvf,
        reference: &r::Expr,
    ) -> Result<Option<Arc<dyn PropertyGraph>>> {
        let ast::TvfArgumentValue::Expr(expr) = &tvf.args[0].value else {
            return Err(Error::unsupported(NON_SCALAR_GRAPH_EXPAND_ARGUMENT));
        };
        let r::Expr::Literal {
            value: r::Value::String(graph_name),
            ..
        } = reference
        else {
            return Ok(None);
        };
        let path: Vec<&str> = graph_name
            .split('.')
            .filter(|segment| !segment.is_empty())
            .collect();
        if path.is_empty() {
            return Err(Error::invalid_clause(
                None,
                "property_graph name cannot be empty",
            ));
        }
        self.property_graph_named(&path, Some(expr.span()))
            .map(Some)
    }
}

fn graph_expand_signature() -> TableValuedFunctionSignature {
    use crate::catalog::TableValuedFunctionArgument as Argument;
    TableValuedFunctionSignature {
        arguments: vec![
            Argument::positional(Type::String),
            Argument::scalar("start_node", Type::String)
                .optional(Some(r::Value::Null))
                .named_only(),
            Argument::scalar("flatten_results", Type::Bool)
                .optional(Some(r::Value::Null))
                .named_only(),
        ],
        result: TableValuedFunctionResult::RelationWithSchema(Vec::new()),
    }
}

fn written_literal<'a>(
    tvf: &ast::Tvf,
    resolution: &'a TvfArgumentResolution,
    name: &str,
    ty: &str,
) -> Result<Option<&'a r::Value>> {
    match resolution.argument.as_expr() {
        Some(r::Expr::Literal {
            value: r::Value::Null,
            ..
        }) => Ok(None),
        Some(r::Expr::Literal { value, .. }) => Ok(Some(value)),
        _ => Err(graph_expand_invalid_graph(
            tvf,
            &format!("The '{name}' argument in GRAPH_EXPAND TVF must be a {ty} literal."),
        )),
    }
}

fn expand_graph(
    tvf: &ast::Tvf,
    graph: &dyn PropertyGraph,
    start_node: Option<&str>,
    flatten_results: bool,
) -> Result<(Vec<Column>, r::GraphExpandCall)> {
    let node_tables = graph.node_tables();
    let valid_edges: Vec<DirectedEdge<'_>> = graph
        .edge_tables()
        .iter()
        .filter_map(|edge| edge_direction(edge).map(|direction| DirectedEdge { edge, direction }))
        .collect();
    if node_tables.len() > 1 && valid_edges.is_empty() {
        return Err(graph_expand_invalid_graph(
            tvf,
            &needs_a_valid_edge(!graph.edge_tables().is_empty()),
        ));
    }
    let root = expansion_root(tvf, node_tables, &valid_edges, start_node)?;
    let mut walk = Walk::default();
    if let Some(repeated) = walk.follow(root, &valid_edges) {
        return Err(graph_expand_invalid_graph(
            tvf,
            &format!(
                "The subgraph reachable from start node '{}' contains a cycle involving node \
                 '{}'. This structure is not supported.",
                root.name(),
                repeated.name(),
            ),
        ));
    }
    if start_node.is_none() && walk.reached.len() != node_tables.len() {
        return Err(graph_expand_invalid_graph(
            tvf,
            "The graph must be connected, but it appears to be disconnected. Please specify a \
             starting node.",
        ));
    }
    let publishes_a_property = walk
        .reached
        .iter()
        .any(|node| !node.element().property_definitions().is_empty())
        || walk
            .followed
            .iter()
            .any(|followed| edge_publishes_columns(followed.edge));
    if !publishes_a_property {
        return Err(graph_expand_invalid_graph(
            tvf,
            "No columns are selected. Please ensure at least one property is defined on a node \
             or edge table.",
        ));
    }
    // SHORTCUT: a fork, a chain, a diamond or parallel edges answer one left join per edge, and
    // a table reached twice is named for the edge reaching it, as `e2_d_id`. Replace this
    // refusal with a join per followed edge and that naming rule.
    let joining_edge = match (&walk.reached[..], &walk.followed[..]) {
        ([_], []) => None,
        ([_, _], [edge]) => Some(*edge),
        _ => {
            return Err(graph_expand_static_schema_gap(
                "the expansion reaches more than two node tables or more than one edge, and \
                 what a wider one expands to is not implemented",
            ));
        }
    };
    // SHORTCUT: a measure property expands to a MEASURE-typed column. Replace this refusal with
    // a resolved column bound to the measure's definition and its source keys.
    if graph
        .property_declarations()
        .iter()
        .any(|property| property.kind() == GraphPropertyKind::Measure)
    {
        return Err(graph_expand_static_schema_gap(
            "the catalog graph declares a measure property whose definition and source keys \
             are not yet bound to an expanded result column",
        ));
    }
    // SHORTCUT: flatten_results => FALSE over a join publishes each joined table as one
    // ROW-typed column, which can be read by field but neither selected nor passed to a
    // function. Replace this refusal with a ROW type in `Type`.
    if !flatten_results && joining_edge.is_some() {
        return Err(graph_expand_static_schema_gap(
            "flatten_results => FALSE over a join answers a ROW-typed column, which has no \
             resolved type yet",
        ));
    }
    let mut published = Published::new(tvf, flatten_results);
    let values = published.element(root.element())?;
    let joined = match joining_edge {
        None => None,
        Some(followed) => {
            let edge = followed.edge;
            let edge_values = if edge_publishes_columns(edge) {
                published.element(edge.element())?
            } else {
                Vec::new()
            };
            let left = followed.left();
            let values = published.element(left.element())?;
            let entered_keys = join_keys(edge, followed.direction.entered(edge))?;
            let left_keys = join_keys(edge, followed.direction.left(edge))?;
            Some(r::GraphExpandJoin::new(
                Arc::clone(edge),
                followed.direction,
                edge_values,
                Arc::clone(left),
                values,
                entered_keys,
                left_keys,
            ))
        }
    };
    let call = r::GraphExpandCall::new(Arc::clone(root), values, joined);
    Ok((published.schema, call))
}

fn expansion_root<'g>(
    tvf: &ast::Tvf,
    node_tables: &'g [Arc<GraphNodeTable>],
    valid_edges: &[DirectedEdge<'_>],
    start_node: Option<&str>,
) -> Result<&'g Arc<GraphNodeTable>> {
    let roots: Vec<&Arc<GraphNodeTable>> = node_tables
        .iter()
        .filter(|node| {
            !valid_edges
                .iter()
                .any(|edge| Arc::ptr_eq(edge.left(), node))
        })
        .collect();
    if roots.is_empty() && !node_tables.is_empty() {
        return Err(graph_expand_invalid_graph(
            tvf,
            "Cycle detected in graph relationships. The semantic view requires an acyclic \
             graph.",
        ));
    }
    if let Some(start_node) = start_node {
        return node_tables
            .iter()
            .find(|node| folded(node.name()) == folded(start_node))
            .ok_or_else(|| {
                graph_expand_invalid_graph(
                    tvf,
                    &format!(
                        "The provided start_node '{start_node}' does not exist or is not a valid \
                         node in the graph."
                    ),
                )
            });
    }
    match roots[..] {
        [] => Err(graph_expand_static_schema_gap(
            "the catalog graph has no node table",
        )),
        [only] => Ok(only),
        _ => {
            let mut names: Vec<&str> = roots.iter().map(|root| root.name()).collect();
            names.sort_unstable();
            let count = names.len();
            let mut found = names[..count.min(ROOT_NAMES_LISTED)].join(", ");
            if count > ROOT_NAMES_LISTED {
                found.push_str(", ...");
            }
            Err(graph_expand_invalid_graph(
                tvf,
                &format!(
                    "The graph has multiple root node tables ({count}), but no start_node was \
                     provided. Please specify a start_node. Root node tables found: {found}.",
                ),
            ))
        }
    }
}

#[derive(Clone, Copy)]
struct DirectedEdge<'g> {
    edge: &'g Arc<GraphEdgeTable>,
    direction: r::GraphEdgeDirection,
}

impl<'g> DirectedEdge<'g> {
    fn entered(self) -> &'g Arc<GraphNodeTable> {
        self.direction.entered(self.edge).node_table()
    }

    fn left(self) -> &'g Arc<GraphNodeTable> {
        self.direction.left(self.edge).node_table()
    }
}

#[derive(Default)]
struct Walk<'g> {
    path: Vec<&'g Arc<GraphNodeTable>>,
    reached: Vec<&'g Arc<GraphNodeTable>>,
    followed: Vec<DirectedEdge<'g>>,
}

impl<'g> Walk<'g> {
    fn follow(
        &mut self,
        node: &'g Arc<GraphNodeTable>,
        valid_edges: &[DirectedEdge<'g>],
    ) -> Option<&'g Arc<GraphNodeTable>> {
        if self.path.iter().any(|seen| Arc::ptr_eq(seen, node)) {
            return Some(node);
        }
        if self.reached.iter().any(|seen| Arc::ptr_eq(seen, node)) {
            return None;
        }
        self.reached.push(node);
        self.path.push(node);
        for edge in valid_edges {
            if Arc::ptr_eq(edge.entered(), node) {
                self.followed.push(*edge);
                if let Some(repeated) = self.follow(edge.left(), valid_edges) {
                    return Some(repeated);
                }
            }
        }
        self.path.pop();
        None
    }
}

struct Published<'c> {
    tvf: &'c ast::Tvf,
    flatten_results: bool,
    schema: Vec<Column>,
}

impl<'c> Published<'c> {
    fn new(tvf: &'c ast::Tvf, flatten_results: bool) -> Self {
        Published {
            tvf,
            flatten_results,
            schema: Vec::new(),
        }
    }

    fn element(&mut self, element: &InstalledGraphElementTable) -> Result<Vec<GraphPropertyValue>> {
        let mut definitions: Vec<&InstalledGraphPropertyDefinition> =
            element.property_definitions().iter().collect();
        definitions.sort_by(|left, right| {
            left.declaration()
                .name()
                .as_bytes()
                .cmp(right.declaration().name().as_bytes())
        });
        let mut values = Vec::with_capacity(definitions.len());
        for definition in &definitions {
            values.push(definition.value().clone());
            self.column(
                element,
                definition.declaration().name(),
                definition.declaration().ty(),
            )?;
        }
        let columns = element.input_table().columns();
        for key in element.key_columns() {
            let column = columns
                .get(*key)
                .ok_or_else(|| graph_expand_static_schema_gap("a key names no input column"))?;
            if !definitions.iter().any(|definition| {
                definition
                    .declaration()
                    .name()
                    .eq_ignore_ascii_case(column.name())
            }) {
                values.push(GraphPropertyValue::InputColumn(*key));
                self.column(element, column.name(), column.ty())?;
            }
        }
        Ok(values)
    }

    fn column(
        &mut self,
        element: &InstalledGraphElementTable,
        name: &str,
        ty: &Type,
    ) -> Result<()> {
        let name = if self.flatten_results {
            format!("{}_{name}", element.name())
        } else {
            name.to_owned()
        };
        if self.flatten_results
            && let Some(earlier) = self
                .schema
                .iter()
                .find(|column| folded(column.name()) == folded(&name))
        {
            return Err(graph_expand_invalid_graph(
                self.tvf,
                &format!(
                    "Duplicate column alias '{name}' generated by semantic graph. It conflicts \
                     with '{}'. Please use a different property alias to avoid duplication.",
                    earlier.name(),
                ),
            ));
        }
        self.schema.push(Column::new(name, ty.clone()));
        Ok(())
    }
}

fn folded(name: &str) -> String {
    name.to_lowercase()
}

fn edge_direction(edge: &GraphEdgeTable) -> Option<r::GraphEdgeDirection> {
    if !references_the_node_key(edge.source()) || !references_the_node_key(edge.destination()) {
        return None;
    }
    let key = edge.element().key_columns();
    if same_columns(key, edge.source().edge_columns()) {
        Some(r::GraphEdgeDirection::Forward)
    } else if same_columns(key, edge.destination().edge_columns())
        && !Arc::ptr_eq(edge.source().node_table(), edge.destination().node_table())
    {
        Some(r::GraphEdgeDirection::Reverse)
    } else {
        None
    }
}

fn references_the_node_key(reference: &InstalledGraphNodeTableReference) -> bool {
    same_columns(
        reference.node_columns(),
        reference.node_table().element().key_columns(),
    )
}

fn same_columns(left: &[usize], right: &[usize]) -> bool {
    left.iter().all(|column| right.contains(column))
        && right.iter().all(|column| left.contains(column))
}

fn edge_publishes_columns(edge: &GraphEdgeTable) -> bool {
    let columns = edge.element().input_table().columns();
    let is_an_endpoint_column = |definition: &InstalledGraphPropertyDefinition| {
        let GraphPropertyValue::InputColumn(input_column) = definition.value() else {
            return false;
        };
        (edge.source().edge_columns().contains(input_column)
            || edge.destination().edge_columns().contains(input_column))
            && columns.get(*input_column).is_some_and(|column| {
                column
                    .name()
                    .eq_ignore_ascii_case(definition.declaration().name())
            })
    };
    !edge
        .element()
        .property_definitions()
        .iter()
        .all(is_an_endpoint_column)
}

fn join_keys(
    edge: &GraphEdgeTable,
    reference: &InstalledGraphNodeTableReference,
) -> Result<Vec<r::GraphExpandJoinKey>> {
    let node = reference.node_table().element();
    reference
        .node_columns()
        .iter()
        .zip(reference.edge_columns())
        .map(|(node_column, edge_column)| {
            let node_side = read_by_name(node, *node_column)?;
            let edge_side = read_by_name(edge.element(), *edge_column)?;
            // SHORTCUT: a property that renames a join column to another type answers an
            // internal error in BigQuery, which settles nothing. Replace this refusal once the
            // service answers such a join.
            if (node_side.renamed || edge_side.renamed) && !node_side.ty.equals(&edge_side.ty) {
                return Err(graph_expand_static_schema_gap(
                    "a property renames a join column to another type, and what that join \
                     answers is not measured",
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

fn read_by_name(element: &InstalledGraphElementTable, column: usize) -> Result<JoinSide> {
    let input = element
        .input_table()
        .columns()
        .get(column)
        .ok_or_else(|| graph_expand_static_schema_gap("a join names no input column"))?;
    Ok(match element.find_property_definition(input.name()) {
        Some(definition) => JoinSide {
            value: definition.value().clone(),
            ty: definition.declaration().ty().clone(),
            renamed: *definition.value() != GraphPropertyValue::InputColumn(column),
        },
        None => JoinSide {
            value: GraphPropertyValue::InputColumn(column),
            ty: input.ty().clone(),
            renamed: false,
        },
    })
}

fn needs_a_valid_edge(every_edge_was_ambiguous: bool) -> String {
    let mut reason =
        String::from("Graph must have at least one valid edge if there are multiple node tables.");
    if every_edge_was_ambiguous {
        reason.push_str(
            " All edges were ignored because they are ambiguous (not clearly many-to-one or \
             one-to-one).",
        );
    }
    reason
}

fn graph_expand_invalid_graph(tvf: &ast::Tvf, reason: &str) -> Error {
    Error::catalog_failure(
        Some(tvf.span),
        invalid_tvf_sentence_because("GRAPH_EXPAND", reason),
    )
}

fn graph_expand_static_schema_gap(reason: &str) -> Error {
    Error::unsupported(format!(
        "GRAPH_EXPAND is implemented for one node table, or two joined by one edge; {reason}"
    ))
}
