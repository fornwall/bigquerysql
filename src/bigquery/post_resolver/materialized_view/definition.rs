use super::*;
use r::visit::Node;
use std::collections::{HashMap, HashSet, hash_map::Entry};
use std::rc::Rc;

/// A column by its namespace, which each visit of a stored body has of its own, and its id.
pub(super) type Column = (usize, usize);

/// What lies between a scan and the output of the materialized view.
#[derive(Clone, Copy, Default, PartialEq, Eq, Hash)]
pub(super) struct Ancestors {
    pub(super) projected: bool,
    pub(super) projected_input: bool,
    pub(super) filtered: bool,
    pub(super) relational: bool,
    pub(super) aggregated: bool,
    pub(super) indirect: bool,
}

#[derive(Clone, Copy)]
pub(super) struct Aggregate<'a> {
    pub(super) base: &'a r::AggregateBase,
    pub(super) namespace: usize,
    pub(super) ancestors: Ancestors,
    pub(super) block: usize,
}

/// The subqueries around a node: the innermost, and whether any is an `IN` subquery.
#[derive(Clone, Copy, Default, PartialEq, Eq, Hash)]
pub(super) struct Enclosing {
    pub(super) subquery: Option<r::SubqueryType>,
    pub(super) is_in_membership: bool,
}

/// A stored body or `WITH` entry by its address, in one of the contexts it is read in.
#[derive(Clone, Copy, Default, PartialEq, Eq, Hash)]
struct Occurrence {
    body: usize,
    namespace: usize,
    ancestors: Ancestors,
    binding: usize,
    enclosing: Enclosing,
}

/// The visits to each body, and the namespace of its columns.
#[derive(Default)]
struct Occurrences(HashMap<Occurrence, (usize, usize)>);

impl Occurrences {
    /// Whether to visit `body`, and the namespace of its columns, `namespace` if they are new. Two
    /// visits show that it repeats its tables, and a third would find nothing else.
    fn enter(&mut self, body: Occurrence, namespace: usize) -> (bool, usize) {
        let (visits, known) = self.0.entry(body).or_default();
        if *visits == 2 {
            return (false, *known);
        }
        *visits += 1;
        *known = namespace;
        (true, namespace)
    }
}

#[derive(Clone, Copy)]
struct Visit<'a> {
    node: Node<'a>,
    scope: Option<usize>,
    namespace: usize,
    ancestors: Ancestors,
    block: usize,
}

impl<'a> Visit<'a> {
    fn reaching(self, node: Node<'a>) -> Self {
        Visit { node, ..self }
    }

    fn entering(self, scan: &'a r::Scan, scope: Option<usize>, namespace: usize) -> Self {
        Visit {
            node: Node::Scan(scan),
            scope,
            namespace,
            ..self
        }
    }
}

/// The query of the view, or a subquery in it.
#[derive(Default)]
pub(super) struct Block {
    parent: usize,
    pub(super) enclosing: Enclosing,
    pub(super) has_table: bool,
}

/// The query of a materialized view with every view, routine and `WITH` entry it reads in place.
pub(super) struct Definition<'a> {
    pub(super) nodes: Vec<Node<'a>>,
    normalized: normalized::Normalized<'a>,
    pub(super) aggregates: Vec<Aggregate<'a>>,
    /// Unsupported operations, each with its block.
    pub(super) operations: Vec<(&'static str, usize)>,
    pub(super) blocks: Vec<Block>,
    pub(super) constant_relation: bool,
    /// The columns each column is a copy of.
    aliases: HashMap<Column, Vec<Column>>,
    /// The tables read, a repeated one more than once.
    pub(super) sources: Vec<String>,
    pivot_keys: Vec<Column>,
    /// What transforms the output of each aggregation, with its block.
    pub(super) productions: Vec<(Ancestors, usize)>,
    /// The source, written path and block of each sampled table.
    pub(super) samples: Vec<(String, &'a str, usize)>,
}

/// The stored bodies under the query of a materialized view, and the sources written in them.
#[derive(Default)]
pub(super) struct StoredBodies {
    views: HashMap<String, Rc<crate::Analysis>>,
    routines: HashSet<*const ()>,
    pub(super) reads_a_snapshot: bool,
    /// The name of the first table function.
    pub(super) table_function: Option<String>,
}

impl StoredBodies {
    pub(super) fn of(query: &r::Scan, catalog: &dyn crate::Catalog) -> Result<Self> {
        let mut bodies = StoredBodies::default();
        bodies.read(Node::Scan(query), false, catalog)?;
        Ok(bodies)
    }

    fn read(&mut self, node: Node<'_>, stored: bool, catalog: &dyn crate::Catalog) -> Result<()> {
        for node in node.descendants() {
            match node {
                Node::Scan(r::Scan::Table(table)) => {
                    let kind = table.table.kind();
                    self.reads_a_snapshot |= kind == Some(TableKind::Snapshot);
                    if kind == Some(TableKind::View)
                        && let Entry::Vacant(view) =
                            self.views.entry(source_name(catalog, &*table.table))
                        && let Some(body) = catalog.resolved_view_body(&*table.table)?
                    {
                        let body = view.insert(body).clone();
                        self.read(Node::Statement(body.statement()), true, catalog)?;
                    }
                }
                Node::Scan(r::Scan::Tvf(tvf)) => {
                    let name = match &tvf.tvf {
                        r::TableValuedFunctionIdentity::Builtin(function) => {
                            function.name().to_owned()
                        }
                        r::TableValuedFunctionIdentity::Catalog(function) => {
                            let canonical = catalog.canonical_table_function_name(&**function);
                            let canonical = canonical.filter(|_| stored);
                            canonical.unwrap_or_else(|| function.name_path().join("."))
                        }
                        r::TableValuedFunctionIdentity::GraphExpand(_) => {
                            return Err(Error::unsupported(
                                "a graph table function in a materialized view",
                            ));
                        }
                    };
                    self.table_function.get_or_insert(name);
                    if let r::TableValuedFunctionIdentity::Catalog(function) = &tvf.tvf
                        && let Some(body) = function.resolved_body()
                        && self.routines.insert(std::ptr::from_ref(body).cast())
                    {
                        self.read(Node::Scan(body), true, catalog)?;
                    }
                }
                Node::Expr(expr) => {
                    if let Some(function) = expr.user_defined_function()
                        && let Some(body) = function.resolved_body()
                        && self.routines.insert(std::ptr::from_ref(body.expr).cast())
                    {
                        for node in body.nodes() {
                            self.read(node, true, catalog)?;
                        }
                    }
                }
                _ => {}
            }
        }
        Ok(())
    }
}

impl<'a> Definition<'a> {
    pub(super) fn collect(
        query: &'a r::Scan,
        bodies: &'a StoredBodies,
        catalog: &dyn crate::Catalog,
    ) -> Result<Self> {
        let mut result = Self {
            nodes: Vec::new(),
            normalized: normalized::Normalized::new(query),
            aggregates: Vec::new(),
            operations: Vec::new(),
            blocks: vec![Block::default()],
            constant_relation: false,
            aliases: HashMap::new(),
            sources: Vec::new(),
            pivot_keys: Vec::new(),
            productions: Vec::new(),
            samples: Vec::new(),
        };
        let mut scopes: Vec<(Option<usize>, &'a [r::WithEntry], usize)> = Vec::new();
        let mut pending = vec![Visit {
            node: Node::Scan(query),
            scope: None,
            namespace: 0,
            ancestors: Ancestors::default(),
            block: 0,
        }];
        let mut occurrences = Occurrences::default();
        // For each namespace, the number of the table function call it is the body of, or 0.
        let mut namespaces = vec![0];
        let mut bindings = HashMap::new();
        let mut relation_arguments = HashMap::new();
        let mut children = Vec::new();
        while let Some(mut visit) = pending.pop() {
            let Visit {
                node,
                scope,
                namespace,
                block,
                ..
            } = visit;
            let enclosing = result.blocks[block].enclosing;
            let scan = match node {
                Node::Scan(scan) => scan,
                Node::Expr(r::Expr::SubqueryExpr(subquery)) => {
                    let kind = subquery.subquery_type;
                    result.blocks.push(Block {
                        parent: block,
                        enclosing: Enclosing {
                            subquery: Some(kind),
                            is_in_membership: enclosing.is_in_membership
                                || kind == r::SubqueryType::In,
                        },
                        has_table: false,
                    });
                    result.nodes.push(node);
                    pending.push(Visit {
                        node: Node::Scan(&subquery.subquery),
                        ancestors: Ancestors::default(),
                        block: result.blocks.len() - 1,
                        ..visit
                    });
                    let input = subquery.in_expr.as_deref();
                    pending.extend(input.map(|input| visit.reaching(Node::Expr(input))));
                    continue;
                }
                _ => {
                    result.nodes.push(node);
                    node.children(&mut children);
                    pending.extend(children.drain(..).rev().map(|child| visit.reaching(child)));
                    if let Some(expr) = node.as_expr()
                        && let Some(function) = expr.user_defined_function()
                        && let Some(body) = function.resolved_body()
                    {
                        result.transformed_by_a_function(expr, body.expr, block);
                        let occurrence = Occurrence {
                            body: std::ptr::from_ref(body.expr) as usize,
                            enclosing,
                            ..Occurrence::default()
                        };
                        let (follow, namespace) = occurrences.enter(occurrence, namespaces.len());
                        if follow {
                            namespaces.push(0);
                            pending.extend(body.nodes().rev().map(|node| Visit {
                                node,
                                scope: None,
                                namespace,
                                ancestors: Ancestors::default(),
                                block,
                            }));
                        }
                    }
                    continue;
                }
            };
            result.normalized.scan(scan, namespace);
            match scan {
                r::Scan::With(with) => {
                    let query = &with.query;
                    result.normalized.input(scan, namespace, query, namespace);
                    scopes.push((scope, &with.entries, namespace));
                    pending.push(visit.entering(query, Some(scopes.len() - 1), namespace));
                    continue;
                }
                r::Scan::WithRef(reference) => {
                    visit.ancestors.indirect = true;
                    let mut lookup = scope;
                    while let Some(index) = lookup {
                        let (parent, entries, source) = scopes[index];
                        lookup = parent;
                        let mut entries = entries.iter();
                        let Some(entry) = entries
                            .find(|entry| entry.name.eq_ignore_case(&reference.with_query_name))
                        else {
                            continue;
                        };
                        let query = &entry.subquery;
                        result.normalized.input(scan, namespace, query, source);
                        for (output, input) in reference.column_list.iter().zip(query.column_list())
                        {
                            result.alias((namespace, output.id), (source, input.id));
                        }
                        let occurrence = Occurrence {
                            body: std::ptr::from_ref(entry) as usize,
                            namespace: source,
                            ancestors: visit.ancestors,
                            enclosing,
                            ..Occurrence::default()
                        };
                        if occurrences.enter(occurrence, source).0 {
                            pending.push(visit.entering(query, Some(index), source));
                        }
                        break;
                    }
                    continue;
                }
                r::Scan::Table(table) => {
                    let name = source_name(catalog, &*table.table);
                    if let Some(body) = bodies.views.get(&name) {
                        visit.ancestors.indirect = true;
                        let r::Statement::Query(view) = body.statement() else {
                            return Err(Error::unsupported(
                                "a stored view body that is not a resolved query",
                            ));
                        };
                        let occurrence = Occurrence {
                            body: Rc::as_ptr(body) as usize,
                            ancestors: visit.ancestors,
                            enclosing,
                            ..Occurrence::default()
                        };
                        let (follow, source) = occurrences.enter(occurrence, namespaces.len());
                        let query = &view.query;
                        result.normalized.input(scan, namespace, query, source);
                        let columns = table.column_list.iter().zip(&table.column_index_list);
                        for (output, index) in columns {
                            if let Some(input) = view.output_columns.get(*index) {
                                result.alias((namespace, output.id), (source, input.column.id));
                            }
                        }
                        if follow {
                            namespaces.push(0);
                            pending.push(visit.entering(query, None, source));
                        }
                        continue;
                    }
                    result.blocks[block].has_table = true;
                    result.sources.push(name);
                }
                r::Scan::Project(project) => {
                    for computed in &project.exprs {
                        if let Some(input) = direct_aggregate_output_column(&computed.expr) {
                            result.alias((namespace, computed.column.id), (namespace, input.id));
                        } else {
                            visit.ancestors.projected = true;
                            visit.ancestors.projected_input |=
                                reads_a_column_of(&computed.expr, project.input.column_list());
                        }
                    }
                }
                r::Scan::Filter(_) => visit.ancestors.filtered = true,
                r::Scan::Aggregate(aggregate) => {
                    result.aggregates.push(Aggregate {
                        base: &aggregate.base,
                        namespace,
                        ancestors: visit.ancestors,
                        block,
                    });
                    result.productions.push((visit.ancestors, block));
                    visit.ancestors.aggregated = true;
                }
                r::Scan::Pivot(pivot) => {
                    result.productions.push((visit.ancestors, block));
                    let keys = pivot.group_by_list.iter();
                    let keys = keys.map(|key| (namespace, key.column.id));
                    result.pivot_keys.extend(keys);
                    visit.ancestors.aggregated = true;
                }
                r::Scan::SetOperation(set) => {
                    for input in &set.input_item_list {
                        for (output, input) in set.column_list.iter().zip(&input.output_column_list)
                        {
                            let inputs = result.aliases.entry((namespace, output.id));
                            inputs.or_default().push((namespace, input.id));
                        }
                    }
                    visit.ancestors.relational = true;
                }
                r::Scan::Array(array) => {
                    if array.array_offset_column.is_some() {
                        let operation = (ANALYTIC_OR_OFFSET_OPERATION, block);
                        result.operations.push(operation);
                    }
                    visit.ancestors.relational = true;
                }
                r::Scan::Join(_) | r::Scan::Unpivot(_) => visit.ancestors.relational = true,
                r::Scan::OrderBy(_) => result.operations.push((SORT_OPERATION, block)),
                r::Scan::LimitOffset(_) => result.operations.push((LIMIT_OPERATION, block)),
                r::Scan::Analytic(_) => {
                    let operation = (ANALYTIC_OR_OFFSET_OPERATION, block);
                    result.operations.push(operation);
                }
                r::Scan::SingleRow => {
                    result.constant_relation |= block == 0 && visit.ancestors.relational;
                }
                r::Scan::MatchRecognize(_) => {
                    result.productions.push((
                        Ancestors {
                            projected: true,
                            projected_input: true,
                            ..visit.ancestors
                        },
                        block,
                    ));
                    visit.ancestors.aggregated = true;
                }
                r::Scan::Sample(sample) => {
                    if let r::Scan::Table(table) = &*sample.input_scan {
                        let source = source_name(catalog, &*table.table);
                        result.samples.push((source, &table.path, block));
                    }
                }
                r::Scan::Tvf(tvf) => {
                    if let r::TableValuedFunctionIdentity::Catalog(function) = &tvf.tvf
                        && let Some(body) = function.resolved_body()
                    {
                        let next = bindings.len() + 1;
                        let call = std::ptr::from_ref(&**tvf);
                        let binding = *bindings
                            .entry((call, namespaces[namespace]))
                            .or_insert(next);
                        let arguments = tvf.argument_list.iter().rev();
                        let arguments = arguments.filter_map(r::TvfArgument::as_expr);
                        pending.extend(arguments.map(|expr| visit.reaching(Node::Expr(expr))));
                        let occurrence = Occurrence {
                            body: std::ptr::from_ref(body) as usize,
                            ancestors: visit.ancestors,
                            binding,
                            enclosing,
                            ..Occurrence::default()
                        };
                        let (follow, source) = occurrences.enter(occurrence, namespaces.len());
                        result.normalized.input(scan, namespace, body, source);
                        if follow {
                            namespaces.push(binding);
                            let parameters = &tvf.function_call_signature.arguments;
                            for (parameter, argument) in parameters.iter().zip(&tvf.argument_list) {
                                if let (Some(name), Some(relation)) =
                                    (&parameter.name, argument.as_relation())
                                {
                                    relation_arguments.insert(
                                        (source, name.to_lower()),
                                        (relation, scope, namespace),
                                    );
                                }
                            }
                            pending.push(visit.entering(body, None, source));
                        }
                        result.nodes.push(node);
                        continue;
                    }
                }
                r::Scan::RelationArgument(argument) => {
                    let name = (namespace, argument.name.to_lower());
                    let Some(&(relation, scope, source)) = relation_arguments.get(&name) else {
                        return Err(Error::unsupported(
                            "an unbound table-function relation argument",
                        ));
                    };
                    let query = &relation.scan;
                    result.normalized.input(scan, namespace, query, source);
                    let inputs = &relation.argument_column_list;
                    for (output, input) in argument.column_list.iter().zip(inputs) {
                        result.alias((namespace, output.id), (source, input.id));
                    }
                    pending.push(visit.entering(query, scope, source));
                    continue;
                }
                r::Scan::DifferentialPrivacyAggregate(_)
                | r::Scan::AggregationThresholdAggregate(_)
                | r::Scan::Recursive(_)
                | r::Scan::RecursiveRef(_)
                | r::Scan::GraphRef(_)
                | r::Scan::GraphPattern(_)
                | r::Scan::GraphNode(_)
                | r::Scan::GraphEdge(_)
                | r::Scan::GraphPath(_)
                | r::Scan::GraphLinear(_)
                | r::Scan::GraphTable(_)
                | r::Scan::GraphCall(_) => {
                    return Err(Error::unsupported(
                        "a materialized view that reads a graph, a recursive query or a private \
                         aggregation",
                    ));
                }
            }
            result.nodes.push(node);
            node.children(&mut children);
            pending.extend(children.drain(..).rev().map(|child| visit.reaching(child)));
        }
        for index in (1..result.blocks.len()).rev() {
            let Block {
                parent, has_table, ..
            } = result.blocks[index];
            result.blocks[parent].has_table |= has_table;
        }
        Ok(result)
    }

    /// Records that `output` is a copy of `input`.
    fn alias(&mut self, output: Column, input: Column) {
        self.aliases.insert(output, vec![input]);
    }

    /// Records the aggregation `call` as transformed if its function's `body` does more than
    /// return the result of an aggregate function.
    fn transformed_by_a_function(&mut self, call: &r::Expr, body: &r::Expr, block: usize) {
        let aggregates = matches!(
            call,
            r::Expr::AggregateFunctionCall(_) | r::Expr::ArrayAggregate(_)
        );
        if !aggregates || direct_aggregate_output_column(body).is_some() {
            return;
        }
        let computes_the_call = |aggregate: &&Aggregate<'_>| {
            let mut columns = aggregate.base.aggregate_list.iter();
            columns.any(|column| std::ptr::eq(&column.expr, call))
        };
        let aggregate = self.aggregates.iter().rev().find(computes_the_call);
        let transformed = Ancestors {
            projected: true,
            projected_input: true,
            ..aggregate.map_or_else(Ancestors::default, |aggregate| aggregate.ancestors)
        };
        self.productions.push((transformed, block));
    }

    pub(super) fn normalized_sources(
        &self,
        catalog: &dyn crate::Catalog,
    ) -> Result<normalized::NormalizedSources> {
        self.normalized.sources(catalog, &self.aliases)
    }

    pub(super) fn hidden_grouping_key(&self, outputs: &[r::OutputColumn]) -> Result<()> {
        let mut reached = HashSet::new();
        let mut pending: Vec<_> = outputs.iter().map(|output| (0, output.column.id)).collect();
        while let Some(column) = pending.pop() {
            if reached.insert(column)
                && let Some(inputs) = self.aliases.get(&column)
            {
                pending.extend(inputs);
            }
        }
        let aggregates = self.aggregates.iter().filter(|it| it.block == 0);
        let keys_of = |it: &Aggregate<'_>| {
            let keys = it.base.group_by_list.iter();
            keys.map(|key| (it.namespace, key.column.id)).collect()
        };
        let key_lists: Vec<Vec<Column>> = aggregates.map(keys_of).collect();
        for keys in key_lists.iter().chain([&self.pivot_keys]) {
            if let Some(index) = keys.iter().position(|key| !reached.contains(key)) {
                return reject(format!(
                    "Grouping key {} of {} is not an output column.",
                    index + 1,
                    keys.len()
                ));
            }
        }
        Ok(())
    }

    /// Rejects a table read more than once. One that only a subquery repeats is not in the plan's
    /// own order.
    pub(super) fn duplicate_source(&self, catalog: &dyn crate::Catalog) -> Result<()> {
        let is_repeated = |name: &&String| self.sources.iter().filter(|it| it == name).count() > 1;
        let Some(repeated) = self.sources.iter().find(is_repeated) else {
            return Ok(());
        };
        let first = self.normalized.first_repeated_table(catalog);
        reject(format!(
            "Incremental materialized view queries may not reference the same table more than \
             once. Table {} was seen multiple times.",
            first.as_ref().unwrap_or(repeated)
        ))
    }
}

fn reads_a_column_of(expr: &r::Expr, columns: &[r::ResolvedColumn]) -> bool {
    Node::Expr(expr).descendants().any(|node| {
        matches!(
            node,
            Node::Expr(r::Expr::ColumnRef { column, .. })
                if columns.iter().any(|input| input.id == column.id)
        )
    })
}
