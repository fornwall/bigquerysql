use super::*;
mod normalized;
mod occurrences;
use r::visit::Node;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

type Column = (usize, usize);

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(super) enum SourceId {
    Named(String),
    Object(usize),
    Written(String),
}

fn source_id(catalog: Option<&dyn crate::Catalog>, table: &dyn crate::catalog::Table) -> SourceId {
    if table.kind() == Some(crate::catalog::TableKind::InformationSchemaView) {
        return SourceId::Written(table.name().to_owned());
    }
    catalog
        .and_then(|catalog| catalog.canonical_table_name(table))
        .map_or_else(
            || SourceId::Object(std::ptr::from_ref(table).cast::<()>() as usize),
            SourceId::Named,
        )
}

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
    pub(super) scan: &'a r::AggregateScan,
    pub(super) namespace: usize,
    pub(super) ancestors: Ancestors,
    pub(super) block: usize,
}

#[derive(Clone, Copy, Default, PartialEq, Eq, Hash)]
struct BlockContext {
    kind: Option<usize>,
    in_array: bool,
    in_membership: bool,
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

    fn entering(self, node: Node<'a>, scope: Option<usize>, namespace: usize) -> Self {
        Visit {
            node,
            scope,
            namespace,
            ..self
        }
    }
}

#[derive(Default)]
pub(super) struct Block {
    pub(super) parent: Option<usize>,
    pub(super) kind: Option<r::SubqueryType>,
    pub(super) has_table: bool,
    context: BlockContext,
}

pub(super) struct Definition<'a> {
    pub(super) nodes: Vec<Node<'a>>,
    normalized: normalized::Normalized<'a>,
    pub(super) aggregates: Vec<Aggregate<'a>>,
    pub(super) operations: Vec<(&'static str, usize)>,
    pub(super) blocks: Vec<Block>,
    pub(super) rejected_join: bool,
    pub(super) distinct_union: bool,
    pub(super) constant_relation: bool,
    pub(super) aliases: HashMap<Column, Vec<Column>>,
    pub(super) sources: Vec<(SourceId, String)>,
    pub(super) pivot_keys: Vec<Column>,
    pub(super) productions: Vec<(Ancestors, usize)>,
    pub(super) samples: Vec<(SourceId, String, usize)>,
    pub(super) set_operation: bool,
}

pub(super) fn view_bodies(
    query: &r::Scan,
    catalog: Option<&dyn crate::Catalog>,
) -> Result<HashMap<SourceId, Rc<crate::Analysis>>> {
    let Some(catalog) = catalog else {
        return Ok(HashMap::new());
    };
    let mut bodies = HashMap::new();
    let mut tables = Vec::new();
    let mut followed = HashSet::new();
    collect_views(Node::Scan(query), &mut tables);
    while let Some(table) = tables.pop() {
        let name = source_id(Some(catalog), &*table);
        if !followed.insert(name.clone()) {
            continue;
        }
        if let Some(body) = catalog.resolved_view_body(&*table)? {
            collect_views(Node::Statement(body.statement()), &mut tables);
            bodies.insert(name, body);
        }
    }
    Ok(bodies)
}

fn collect_views(node: Node<'_>, tables: &mut Vec<std::sync::Arc<dyn crate::catalog::Table>>) {
    let mut pending = vec![node];
    let mut functions = HashSet::new();
    while let Some(node) = pending.pop() {
        for node in node.descendants() {
            match node {
                Node::Scan(r::Scan::Table(table))
                    if table.table.kind() == Some(crate::catalog::TableKind::View) =>
                {
                    tables.push(table.table.clone());
                }
                Node::Scan(r::Scan::Tvf(tvf)) => {
                    if let r::TableValuedFunctionIdentity::Catalog(function) = &tvf.tvf
                        && let Some(body) = function.resolved_body()
                    {
                        pending.push(Node::Scan(body));
                    }
                }
                Node::Expr(expr) => {
                    if let Some(function) = expr.user_defined_function()
                        && functions.insert(std::sync::Arc::as_ptr(function))
                        && let Some(body) = function.resolved_body()
                    {
                        pending.extend(body.nodes());
                    }
                }
                _ => {}
            }
        }
    }
}

pub(super) fn written_sources<'a>(
    query: &'a r::Scan,
    bodies: &'a HashMap<SourceId, Rc<crate::Analysis>>,
    catalog: Option<&dyn crate::Catalog>,
) -> Vec<(Node<'a>, bool)> {
    let mut sources = Vec::new();
    let mut pending = vec![(Node::Scan(query), false)];
    let mut children = Vec::new();
    let mut followed = HashSet::new();
    while let Some((node, stored)) = pending.pop() {
        node.children(&mut children);
        pending.extend(children.drain(..).rev().map(|node| (node, stored)));
        let body = match node {
            Node::Scan(r::Scan::Table(table)) => {
                sources.push((node, stored));
                bodies
                    .get(&source_id(catalog, &*table.table))
                    .map(|body| Node::Statement(body.statement()))
            }
            Node::Scan(r::Scan::Tvf(tvf)) => {
                sources.push((node, stored));
                match &tvf.tvf {
                    r::TableValuedFunctionIdentity::Catalog(function) => {
                        function.resolved_body().map(Node::Scan)
                    }
                    r::TableValuedFunctionIdentity::Builtin(_)
                    | r::TableValuedFunctionIdentity::GraphExpand(_) => None,
                }
            }
            Node::Expr(expr) => {
                if let Some(function) = expr.user_defined_function()
                    && let Some(body) = function.resolved_body()
                    && followed.insert(std::ptr::from_ref(body.expr).cast::<()>())
                {
                    pending.extend(body.nodes().rev().map(|node| (node, true)));
                }
                None
            }
            _ => None,
        };
        if let Some(body) = body {
            let identity = match body {
                Node::Statement(statement) => std::ptr::from_ref(statement).cast::<()>(),
                Node::Scan(scan) => std::ptr::from_ref(scan).cast::<()>(),
                Node::Expr(expr) => std::ptr::from_ref(expr).cast::<()>(),
                _ => unreachable!(),
            };
            if followed.insert(identity) {
                pending.push((body, true));
            }
        }
    }
    sources
}

impl<'a> Definition<'a> {
    pub(super) fn collect(
        query: &'a r::Scan,
        bodies: &'a HashMap<SourceId, Rc<crate::Analysis>>,
        catalog: Option<&dyn crate::Catalog>,
    ) -> Result<Self> {
        let mut result = Self {
            nodes: Vec::new(),
            normalized: normalized::Normalized::new(query),
            aggregates: Vec::new(),
            operations: Vec::new(),
            blocks: vec![Block::default()],
            rejected_join: false,
            distinct_union: false,
            constant_relation: false,
            aliases: HashMap::new(),
            sources: Vec::new(),
            pivot_keys: Vec::new(),
            productions: Vec::new(),
            samples: Vec::new(),
            set_operation: false,
        };
        let mut scopes: Vec<(Option<usize>, &'a [r::WithEntry], usize)> = Vec::new();
        let mut pending = vec![Visit {
            node: Node::Scan(query),
            scope: None,
            namespace: 0,
            ancestors: Ancestors::default(),
            block: 0,
        }];
        let mut occurrences = occurrences::Occurrences::default();
        let mut namespace_count = 1;
        let mut binding_ids = HashMap::new();
        let mut namespace_bindings = HashMap::new();
        let mut relation_arguments: HashMap<
            (usize, String),
            (&r::RelationArgument, Option<usize>, usize),
        > = HashMap::new();
        let mut children = Vec::new();
        loop {
            occurrences.finish(pending.len(), &result.sources);
            let Some(mut visit) = pending.pop() else {
                break;
            };
            let Visit {
                node,
                scope,
                namespace,
                block,
                ..
            } = visit;
            if let Node::Scan(scan) = node {
                result.normalized.scan(scan, namespace);
            }
            if let Node::Expr(expr) = node
                && let Some(function) = expr.user_defined_function()
                && let Some(body) = function.resolved_body()
            {
                if matches!(
                    expr,
                    r::Expr::AggregateFunctionCall(_) | r::Expr::ArrayAggregate(_)
                ) && direct_aggregate_output_column(body.expr).is_none()
                {
                    let producing = result
                        .aggregates
                        .iter()
                        .rev()
                        .find(|aggregate| {
                            aggregate
                                .scan
                                .base
                                .aggregate_list
                                .iter()
                                .any(|column| std::ptr::eq(&column.expr, expr))
                        })
                        .map_or_else(Ancestors::default, |aggregate| aggregate.ancestors);
                    result.productions.push((
                        Ancestors {
                            projected: true,
                            projected_input: true,
                            ..producing
                        },
                        block,
                    ));
                }
                result.nodes.push(node);
                node.children(&mut children);
                pending.extend(children.drain(..).rev().map(|child| visit.reaching(child)));
                let (follow, source_namespace, has_table) = occurrences.enter(
                    occurrences::Key {
                        body: std::ptr::from_ref(body.expr) as usize,
                        namespace: 0,
                        ancestors: Ancestors::default(),
                        context: result.blocks[block].context,
                        binding: 0,
                    },
                    pending.len(),
                    &mut result.sources,
                    namespace_count,
                );
                result.blocks[block].has_table |= has_table;
                if follow {
                    namespace_count += 1;
                    let body_visit = Visit {
                        ancestors: Ancestors::default(),
                        ..visit
                    };
                    pending.extend(
                        body.nodes()
                            .rev()
                            .map(|node| body_visit.entering(node, None, source_namespace)),
                    );
                }
                continue;
            }
            match node {
                Node::Scan(scan) => match scan {
                    r::Scan::With(with) => {
                        result
                            .normalized
                            .input(scan, namespace, &with.query, namespace);
                        let local = scopes.len();
                        scopes.push((scope, &with.entries, namespace));
                        pending.push(visit.entering(
                            Node::Scan(&with.query),
                            Some(local),
                            namespace,
                        ));
                        continue;
                    }
                    r::Scan::WithRef(reference) => {
                        visit.ancestors.indirect = true;
                        let mut lookup = scope;
                        while let Some(index) = lookup {
                            let (parent, entries, source_namespace) = scopes[index];
                            if let Some(entry) = entries
                                .iter()
                                .find(|entry| entry.name.eq_ignore_case(&reference.with_query_name))
                            {
                                result.normalized.input(
                                    scan,
                                    namespace,
                                    &entry.subquery,
                                    source_namespace,
                                );
                                result.aliases.extend(
                                    reference
                                        .column_list
                                        .iter()
                                        .zip(entry.subquery.column_list())
                                        .map(|(output, input)| {
                                            (
                                                (namespace, output.id),
                                                vec![(source_namespace, input.id)],
                                            )
                                        }),
                                );
                                let (follow, _, has_table) = occurrences.enter(
                                    occurrences::Key {
                                        body: std::ptr::from_ref(entry) as usize,
                                        namespace: source_namespace,
                                        ancestors: visit.ancestors,
                                        context: result.blocks[block].context,
                                        binding: 0,
                                    },
                                    pending.len(),
                                    &mut result.sources,
                                    source_namespace,
                                );
                                result.blocks[block].has_table |= has_table;
                                if follow {
                                    pending.push(visit.entering(
                                        Node::Scan(&entry.subquery),
                                        Some(index),
                                        source_namespace,
                                    ));
                                }
                                break;
                            }
                            lookup = parent;
                        }
                        continue;
                    }
                    r::Scan::Table(table) => {
                        if let Some(body) = bodies.get(&source_id(catalog, &*table.table)) {
                            visit.ancestors.indirect = true;
                            let r::Statement::Query(query) = body.statement() else {
                                return Err(Error::unsupported(
                                    "a stored view body that is not a resolved query",
                                ));
                            };
                            let (follow, source_namespace, has_table) = occurrences.enter(
                                occurrences::Key {
                                    body: Rc::as_ptr(body) as usize,
                                    namespace: 0,
                                    ancestors: visit.ancestors,
                                    context: result.blocks[block].context,
                                    binding: 0,
                                },
                                pending.len(),
                                &mut result.sources,
                                namespace_count,
                            );
                            result.blocks[block].has_table |= has_table;
                            namespace_count += usize::from(follow);
                            result.normalized.input(
                                scan,
                                namespace,
                                &query.query,
                                source_namespace,
                            );
                            result.aliases.extend(
                                table
                                    .column_list
                                    .iter()
                                    .zip(&table.column_index_list)
                                    .filter_map(|(output, index)| {
                                        query.output_columns.get(*index).map(|input| {
                                            (
                                                (namespace, output.id),
                                                vec![(source_namespace, input.column.id)],
                                            )
                                        })
                                    }),
                            );
                            if follow {
                                pending.push(visit.entering(
                                    Node::Scan(&query.query),
                                    None,
                                    source_namespace,
                                ));
                            }
                            continue;
                        }
                        result.blocks[block].has_table = true;
                        result.sources.push((
                            source_id(catalog, &*table.table),
                            table_name(catalog, &*table.table),
                        ));
                    }
                    r::Scan::Project(project) => {
                        for column in &project.exprs {
                            if direct_aggregate_output_column(&column.expr).is_none() {
                                visit.ancestors.projected = true;
                                visit.ancestors.projected_input |=
                                    reads_a_column_of(&column.expr, project.input.column_list());
                            }
                        }
                        result
                            .aliases
                            .extend(project.exprs.iter().filter_map(|computed| {
                                direct_aggregate_output_column(&computed.expr).map(|input| {
                                    ((namespace, computed.column.id), vec![(namespace, input.id)])
                                })
                            }));
                    }
                    r::Scan::Filter(_) => visit.ancestors.filtered = true,
                    r::Scan::Aggregate(aggregate) => {
                        result.aggregates.push(Aggregate {
                            scan: aggregate,
                            namespace,
                            ancestors: visit.ancestors,
                            block,
                        });
                        result.productions.push((visit.ancestors, block));
                        visit.ancestors.aggregated = true;
                    }
                    r::Scan::Pivot(pivot) => {
                        result.productions.push((visit.ancestors, block));
                        result.pivot_keys.extend(
                            pivot
                                .group_by_list
                                .iter()
                                .map(|key| (namespace, key.column.id)),
                        );
                        visit.ancestors.aggregated = true;
                    }
                    r::Scan::Join(join) => {
                        result.rejected_join |=
                            matches!(join.join_type, r::JoinType::Right | r::JoinType::Full);
                        visit.ancestors.relational = true;
                    }
                    r::Scan::SetOperation(set) => {
                        result.set_operation = true;
                        match set.op_type {
                            r::SetOperationType::UnionAll => {}
                            r::SetOperationType::UnionDistinct => result.distinct_union = true,
                            r::SetOperationType::ExceptDistinct
                            | r::SetOperationType::IntersectDistinct
                            | r::SetOperationType::ExceptAll
                            | r::SetOperationType::IntersectAll => result.rejected_join = true,
                        }
                        for input in &set.input_item_list {
                            for (output, input) in
                                set.column_list.iter().zip(&input.output_column_list)
                            {
                                result
                                    .aliases
                                    .entry((namespace, output.id))
                                    .or_default()
                                    .push((namespace, input.id));
                            }
                        }
                        visit.ancestors.relational = true;
                    }
                    r::Scan::Array(array) => {
                        if array.array_offset_column.is_some() {
                            result
                                .operations
                                .push((ANALYTIC_OR_OFFSET_OPERATION, block));
                        }
                        visit.ancestors.relational = true;
                    }
                    r::Scan::OrderBy(_) => result.operations.push((SORT_OPERATION, block)),
                    r::Scan::LimitOffset(_) => result.operations.push((LIMIT_OPERATION, block)),
                    r::Scan::Analytic(_) => result
                        .operations
                        .push((ANALYTIC_OR_OFFSET_OPERATION, block)),
                    r::Scan::SingleRow => {
                        result.constant_relation |= block == 0 && visit.ancestors.relational;
                    }
                    r::Scan::Unpivot(_) => visit.ancestors.relational = true,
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
                            result.samples.push((
                                source_id(catalog, &*table.table),
                                table.written_path.to_string(),
                                block,
                            ));
                        }
                    }
                    r::Scan::Tvf(tvf) => {
                        if let r::TableValuedFunctionIdentity::Catalog(function) = &tvf.tvf
                            && let Some(body) = function.resolved_body()
                        {
                            let next_binding = binding_ids.len() + 1;
                            let binding = *binding_ids
                                .entry((
                                    std::ptr::from_ref(tvf.as_ref()) as usize,
                                    namespace_bindings.get(&namespace).copied().unwrap_or(0),
                                ))
                                .or_insert(next_binding);
                            for argument in tvf.argument_list.iter().rev() {
                                if let r::TvfArgument::Expr(expr) = argument {
                                    pending.push(visit.reaching(Node::Expr(expr)));
                                }
                            }
                            let (follow, source_namespace, has_table) = occurrences.enter(
                                occurrences::Key {
                                    body: std::ptr::from_ref(body) as usize,
                                    namespace: 0,
                                    ancestors: visit.ancestors,
                                    context: result.blocks[block].context,
                                    binding,
                                },
                                pending.len(),
                                &mut result.sources,
                                namespace_count,
                            );
                            result.blocks[block].has_table |= has_table;
                            result
                                .normalized
                                .input(scan, namespace, body, source_namespace);
                            if follow {
                                namespace_count += 1;
                                namespace_bindings.insert(source_namespace, binding);
                                for (parameter, argument) in tvf
                                    .function_call_signature
                                    .arguments
                                    .iter()
                                    .zip(&tvf.argument_list)
                                {
                                    if let (Some(name), r::TvfArgument::Relation(relation)) =
                                        (&parameter.name, argument)
                                    {
                                        relation_arguments.insert(
                                            (source_namespace, name.to_ascii_lowercase()),
                                            (relation, scope, namespace),
                                        );
                                    }
                                }
                                pending.push(visit.entering(
                                    Node::Scan(body),
                                    None,
                                    source_namespace,
                                ));
                            }
                            result.nodes.push(node);
                            continue;
                        }
                    }
                    r::Scan::RelationArgument(argument) => {
                        let Some((relation, source_scope, source_namespace)) = relation_arguments
                            .get(&(namespace, argument.name.to_ascii_lowercase()))
                        else {
                            return Err(Error::unsupported(
                                "an unbound table-function relation argument",
                            ));
                        };
                        result
                            .normalized
                            .input(scan, namespace, &relation.scan, *source_namespace);
                        result.aliases.extend(
                            argument
                                .column_list
                                .iter()
                                .zip(&relation.argument_column_list)
                                .map(|(output, input)| {
                                    ((namespace, output.id), vec![(*source_namespace, input.id)])
                                }),
                        );
                        pending.push(visit.entering(
                            Node::Scan(&relation.scan),
                            *source_scope,
                            *source_namespace,
                        ));
                        continue;
                    }
                    r::Scan::DifferentialPrivacyAggregate(_)
                    | r::Scan::AggregationThresholdAggregate(_) => {
                        return Err(Error::unsupported("execution of privacy aggregation"));
                    }
                    r::Scan::Recursive(_) | r::Scan::RecursiveRef(_) => {
                        return Err(Error::unsupported(
                            "a materialized view reading a recursive or relation-argument scan",
                        ));
                    }
                    r::Scan::GraphRef(_)
                    | r::Scan::GraphPattern(_)
                    | r::Scan::GraphNode(_)
                    | r::Scan::GraphEdge(_)
                    | r::Scan::GraphPath(_)
                    | r::Scan::GraphLinear(_)
                    | r::Scan::GraphTable(_)
                    | r::Scan::GraphCall(_) => {
                        return Err(Error::unsupported(
                            "a materialized view reading graph scans",
                        ));
                    }
                },
                Node::Expr(expr) => match expr {
                    r::Expr::SubqueryExpr(subquery) => {
                        let local = result.blocks.len();
                        let parent = result.blocks[block].context;
                        let context = BlockContext {
                            kind: Some(subquery.subquery_type as usize),
                            in_array: parent.in_array
                                || subquery.subquery_type == r::SubqueryType::Array,
                            in_membership: parent.in_membership
                                || subquery.subquery_type == r::SubqueryType::In,
                        };
                        result.blocks.push(Block {
                            parent: Some(block),
                            kind: Some(subquery.subquery_type),
                            has_table: false,
                            context,
                        });
                        result.nodes.push(node);
                        pending.push(Visit {
                            node: Node::Scan(&subquery.subquery),
                            ancestors: Ancestors::default(),
                            block: local,
                            ..visit
                        });
                        if let Some(input) = &subquery.in_expr {
                            pending.push(visit.reaching(Node::Expr(input)));
                        }
                        continue;
                    }
                    r::Expr::FunctionCall { .. }
                    | r::Expr::Literal { .. }
                    | r::Expr::ColumnRef { .. }
                    | r::Expr::CatalogColumnRef { .. }
                    | r::Expr::ArgumentRef { .. }
                    | r::Expr::AggregateFunctionCall(_)
                    | r::Expr::ArrayAggregate(_)
                    | r::Expr::AnalyticFunctionCall(_)
                    | r::Expr::Parameter { .. }
                    | r::Expr::Constant { .. }
                    | r::Expr::SystemVariable { .. }
                    | r::Expr::Cast { .. }
                    | r::Expr::MakeStruct { .. }
                    | r::Expr::MakeProto { .. }
                    | r::Expr::GetStructField { .. }
                    | r::Expr::GetProtoField { .. }
                    | r::Expr::GetJsonField { .. }
                    | r::Expr::WithExpr(_)
                    | r::Expr::GraphGetElementProperty(_) => {}
                },
                _ => {}
            }
            result.nodes.push(node);
            node.children(&mut children);
            pending.extend(children.drain(..).rev().map(|child| visit.reaching(child)));
        }
        result.sources = occurrences::saturated(&result.sources);
        for index in (1..result.blocks.len()).rev() {
            if result.blocks[index].has_table
                && let Some(parent) = result.blocks[index].parent
            {
                result.blocks[parent].has_table = true;
            }
        }
        Ok(result)
    }

    pub(super) fn normalized_sources(
        &self,
        catalog: Option<&dyn crate::Catalog>,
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
        for aggregate in &self.aggregates {
            if aggregate.block != 0 {
                continue;
            }
            for (index, key) in aggregate.scan.base.group_by_list.iter().enumerate() {
                if !reached.contains(&(aggregate.namespace, key.column.id)) {
                    return reject(format!(
                        "Grouping key {} of {} is not an output column.",
                        index + 1,
                        aggregate.scan.base.group_by_list.len()
                    ));
                }
            }
        }
        for (index, key) in self.pivot_keys.iter().enumerate() {
            if !reached.contains(key) {
                return reject(format!(
                    "Grouping key {} of {} is not an output column.",
                    index + 1,
                    self.pivot_keys.len()
                ));
            }
        }
        Ok(())
    }

    pub(super) fn duplicate_source(&self) -> Result<()> {
        let mut counts = HashMap::new();
        for (source, _) in &self.sources {
            *counts.entry(source).or_insert(0) += 1;
        }
        if let Some((_, name)) = self
            .sources
            .iter()
            .rev()
            .find(|(source, _)| counts[source] > 1)
        {
            return reject(format!(
                "Incremental materialized view queries may not reference the same table more than once. Table {name} was seen multiple times."
            ));
        }
        Ok(())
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

fn table_name(catalog: Option<&dyn crate::Catalog>, table: &dyn crate::catalog::Table) -> String {
    if table.kind() == Some(crate::catalog::TableKind::InformationSchemaView) {
        return table.name().to_owned();
    }
    catalog
        .and_then(|catalog| catalog.canonical_table_name(table))
        .unwrap_or_else(|| table.name().to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::resolved::visit::{NodeMut, VisitableMut};
    use crate::{Column, SimpleCatalog, SimpleTable};
    use std::sync::Arc;

    fn table(name: &str) -> SimpleTable {
        SimpleTable::new(name, vec![Column::new("x", Type::Int64)])
    }

    fn query(sql: &str, catalog: &SimpleCatalog) -> r::Scan {
        let r::Statement::Query(query) = crate::analyze(sql, catalog).unwrap().into_statement()
        else {
            panic!("expected query");
        };
        query.query
    }

    #[test]
    fn same_named_table_handles_have_separate_source_identity() {
        let catalog = SimpleCatalog::new()
            .with_table(table("t"))
            .with_table(table("u"));
        let mut query = query("SELECT t.x FROM t JOIN u ON t.x=u.x", &catalog);
        query.for_each_node_mut(|node| {
            if let NodeMut::Scan(r::Scan::Table(table_scan)) = node {
                table_scan.table = Arc::new(table("same"));
            }
        });
        let bodies = HashMap::new();
        let separate = Definition::collect(&query, &bodies, None).unwrap();
        assert_ne!(separate.sources[0].0, separate.sources[1].0);
        separate.duplicate_source().unwrap();
        let shared: Arc<dyn crate::catalog::Table> = Arc::new(table("same"));
        query.for_each_node_mut(|node| {
            if let NodeMut::Scan(r::Scan::Table(table_scan)) = node {
                table_scan.table = shared.clone();
            }
        });
        assert!(
            Definition::collect(&query, &bodies, None)
                .unwrap()
                .duplicate_source()
                .is_err()
        );
    }

    #[test]
    fn shared_cte_graph_saturates_occurrences_without_expanding_every_path() {
        std::thread::Builder::new()
            .stack_size(crate::REQUIRED_STACK_SIZE)
            .spawn(|| {
                let catalog = SimpleCatalog::new().with_table(table("t"));
                let mut sql = "WITH c0 AS (SELECT x FROM t)".to_owned();
                for index in 1..40 {
                    sql.push_str(&format!(
                        ", c{index} AS (SELECT x FROM c{} UNION ALL SELECT x FROM c{})",
                        index - 1,
                        index - 1
                    ));
                }
                sql.push_str(" SELECT x FROM c39");
                let query = query(&sql, &catalog);
                let bodies = HashMap::new();
                let definition = Definition::collect(&query, &bodies, None).unwrap();
                assert_eq!(definition.sources.len(), 2);
                assert!(definition.nodes.len() < 1000);
                assert!(definition.normalized_sources(None).unwrap().reads_base);
                assert!(definition.duplicate_source().is_err());
            })
            .unwrap()
            .join()
            .unwrap();
    }

    #[test]
    fn saturated_cte_occurrences_keep_the_rightmost_repeated_source() {
        let catalog = SimpleCatalog::new()
            .with_table(table("t"))
            .with_table(table("u"));
        let query = query(
            "WITH a AS (SELECT x FROM t), b AS (SELECT x FROM u) SELECT x FROM a UNION ALL SELECT x FROM a UNION ALL SELECT x FROM b UNION ALL SELECT x FROM b UNION ALL SELECT x FROM a",
            &catalog,
        );
        let bodies = HashMap::new();
        let definition = Definition::collect(&query, &bodies, None).unwrap();
        assert_eq!(definition.sources.len(), 4);
        assert!(
            definition
                .duplicate_source()
                .unwrap_err()
                .message()
                .ends_with("Table t was seen multiple times.")
        );
    }
}
