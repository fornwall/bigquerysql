use super::*;
use crate::function::{BuiltinFunction, Function};

type ScanKey = (usize, usize);

pub(super) struct Normalized<'a> {
    root: ScanKey,
    order: Vec<ScanKey>,
    scans: HashMap<ScanKey, (&'a r::Scan, Vec<ScanKey>)>,
}

#[derive(Clone, Copy, Default)]
struct Sources {
    empty: bool,
    reads_base: bool,
}

pub(in crate::bigquery::post_resolver::materialized_view) struct NormalizedSources {
    pub(in crate::bigquery::post_resolver::materialized_view) reads_base: bool,
    pub(in crate::bigquery::post_resolver::materialized_view) rejected_cross_join: bool,
}

impl<'a> Normalized<'a> {
    pub(super) fn new(query: &'a r::Scan) -> Self {
        Self {
            root: key(query, 0),
            scans: HashMap::new(),
            order: Vec::new(),
        }
    }

    pub(super) fn scan(&mut self, scan: &'a r::Scan, namespace: usize) {
        let mut pending = Vec::new();
        Node::Scan(scan).children(&mut pending);
        let mut inputs = Vec::new();
        while let Some(node) = pending.pop() {
            match node {
                Node::Scan(input) => inputs.push(key(input, namespace)),
                Node::Expr(_) => {}
                _ => node.children(&mut pending),
            }
        }
        inputs.reverse();
        let scan_key = key(scan, namespace);
        if !self.scans.contains_key(&scan_key) {
            self.order.push(scan_key);
        }
        self.scans.insert(scan_key, (scan, inputs));
    }

    pub(super) fn input(
        &mut self,
        scan: &'a r::Scan,
        namespace: usize,
        input: &'a r::Scan,
        input_namespace: usize,
    ) {
        self.scans.insert(
            key(scan, namespace),
            (scan, vec![key(input, input_namespace)]),
        );
    }

    pub(super) fn sources(
        &self,
        catalog: Option<&dyn crate::Catalog>,
        aliases: &HashMap<Column, Vec<Column>>,
    ) -> Result<NormalizedSources> {
        let mut predicates = HashMap::new();
        for &scan_key in &self.order {
            let (scan, _) = &self.scans[&scan_key];
            let expression = match scan {
                r::Scan::Filter(filter) => Some(&filter.predicate),
                r::Scan::Join(join) => join.join_expr.as_ref(),
                r::Scan::SingleRow
                | r::Scan::Table(_)
                | r::Scan::Array(_)
                | r::Scan::Aggregate(_)
                | r::Scan::DifferentialPrivacyAggregate(_)
                | r::Scan::AggregationThresholdAggregate(_)
                | r::Scan::Project(_)
                | r::Scan::OrderBy(_)
                | r::Scan::LimitOffset(_)
                | r::Scan::SetOperation(_)
                | r::Scan::With(_)
                | r::Scan::WithRef(_)
                | r::Scan::Recursive(_)
                | r::Scan::RecursiveRef(_)
                | r::Scan::Analytic(_)
                | r::Scan::Sample(_)
                | r::Scan::Pivot(_)
                | r::Scan::Unpivot(_)
                | r::Scan::MatchRecognize(_)
                | r::Scan::Tvf(_)
                | r::Scan::RelationArgument(_)
                | r::Scan::GraphRef(_)
                | r::Scan::GraphPattern(_)
                | r::Scan::GraphNode(_)
                | r::Scan::GraphEdge(_)
                | r::Scan::GraphPath(_)
                | r::Scan::GraphLinear(_)
                | r::Scan::GraphTable(_)
                | r::Scan::GraphCall(_) => None,
            };
            if let Some(expression) = expression {
                let mut parts = vec![expression];
                let mut atoms = Vec::new();
                while let Some(part) = parts.pop() {
                    if let r::Expr::FunctionCall {
                        function: Function::Builtin(BuiltinFunction::InternalAnd),
                        args,
                        ..
                    } = part
                    {
                        parts.extend(args.iter().rev());
                    } else {
                        atoms.push(predicate(part, catalog)?);
                    }
                }
                predicates.insert(scan_key, atoms);
            }
        }
        let mut sources = HashMap::new();
        let mut pending = vec![(self.root, false)];
        while let Some((scan_key, exiting)) = pending.pop() {
            if sources.contains_key(&scan_key) {
                continue;
            }
            let Some((scan, inputs)) = self.scans.get(&scan_key) else {
                continue;
            };
            if !exiting {
                pending.push((scan_key, true));
                pending.extend(inputs.iter().rev().map(|input| (*input, false)));
                continue;
            }
            let inputs: Vec<_> = inputs
                .iter()
                .map(|input| sources.get(input).copied().unwrap_or_default())
                .collect();
            let false_predicate = predicates.get(&scan_key).is_some_and(|atoms| {
                atoms
                    .iter()
                    .any(|atom| matches!(atom.value, Some(None | Some(false))))
            });
            let mut value = Sources {
                reads_base: inputs.iter().any(|input: &Sources| input.reads_base),
                empty: inputs.first().is_some_and(|input| input.empty),
            };
            match scan {
                r::Scan::Table(_) if inputs.is_empty() => value.reads_base = true,
                r::Scan::Filter(_) if false_predicate => {
                    value = Sources {
                        empty: true,
                        reads_base: false,
                    }
                }
                r::Scan::Join(join) => {
                    value.empty = match join.join_type {
                        r::JoinType::Inner => {
                            false_predicate || inputs.iter().any(|input| input.empty)
                        }
                        r::JoinType::Left => inputs.first().is_some_and(|input| input.empty),
                        r::JoinType::Right => inputs.get(1).is_some_and(|input| input.empty),
                        r::JoinType::Full => inputs.iter().all(|input| input.empty),
                    };
                    if value.empty {
                        value.reads_base = false;
                    }
                }
                r::Scan::SetOperation(set) => {
                    value.empty = match set.op_type {
                        r::SetOperationType::UnionAll | r::SetOperationType::UnionDistinct => {
                            inputs.iter().all(|input| input.empty)
                        }
                        r::SetOperationType::IntersectAll
                        | r::SetOperationType::IntersectDistinct => {
                            inputs.iter().any(|input| input.empty)
                        }
                        r::SetOperationType::ExceptAll | r::SetOperationType::ExceptDistinct => {
                            inputs.first().is_some_and(|input| input.empty)
                        }
                    };
                    if value.empty {
                        value.reads_base = false;
                    }
                }
                r::Scan::Aggregate(aggregate) if aggregate.base.group_by_list.is_empty() => {
                    value.empty = false;
                }
                r::Scan::SingleRow
                | r::Scan::Table(_)
                | r::Scan::Array(_)
                | r::Scan::Filter(_)
                | r::Scan::Aggregate(_)
                | r::Scan::DifferentialPrivacyAggregate(_)
                | r::Scan::AggregationThresholdAggregate(_)
                | r::Scan::Project(_)
                | r::Scan::OrderBy(_)
                | r::Scan::LimitOffset(_)
                | r::Scan::With(_)
                | r::Scan::WithRef(_)
                | r::Scan::Recursive(_)
                | r::Scan::RecursiveRef(_)
                | r::Scan::Analytic(_)
                | r::Scan::Sample(_)
                | r::Scan::Pivot(_)
                | r::Scan::Unpivot(_)
                | r::Scan::MatchRecognize(_)
                | r::Scan::Tvf(_)
                | r::Scan::RelationArgument(_)
                | r::Scan::GraphRef(_)
                | r::Scan::GraphPattern(_)
                | r::Scan::GraphNode(_)
                | r::Scan::GraphEdge(_)
                | r::Scan::GraphPath(_)
                | r::Scan::GraphLinear(_)
                | r::Scan::GraphTable(_)
                | r::Scan::GraphCall(_) => {}
            }
            sources.insert(scan_key, value);
        }
        let mut rejected_cross_join = false;
        let mut pending = vec![(self.root, Vec::<Vec<Column>>::new())];
        let mut visited = HashSet::new();
        while let Some((scan_key, mut filters)) = pending.pop() {
            if !visited.insert((scan_key, filters.clone())) {
                continue;
            }
            let Some((scan, inputs)) = self.scans.get(&scan_key) else {
                continue;
            };
            if matches!(scan, r::Scan::Filter(_)) {
                filters.extend(predicates.get(&scan_key).into_iter().flatten().map(|atom| {
                    origins(
                        atom.columns.iter().map(|column| (scan_key.0, *column)),
                        aliases,
                    )
                }));
            }
            if let r::Scan::Join(join) = scan
                && join.join_type == r::JoinType::Inner
            {
                let left = origins(
                    join.left
                        .column_list()
                        .iter()
                        .map(|column| (scan_key.0, column.id)),
                    aliases,
                );
                let right = origins(
                    join.right
                        .column_list()
                        .iter()
                        .map(|column| (scan_key.0, column.id)),
                    aliases,
                );
                let own = predicates.get(&scan_key).into_iter().flatten().map(|atom| {
                    origins(
                        atom.columns.iter().map(|column| (scan_key.0, *column)),
                        aliases,
                    )
                });
                rejected_cross_join |= !own.chain(filters.iter().cloned()).any(|columns| {
                    columns.iter().any(|column| left.contains(column))
                        && columns.iter().any(|column| right.contains(column))
                });
            }
            if !matches!(
                scan,
                r::Scan::Filter(_)
                    | r::Scan::Project(_)
                    | r::Scan::With(_)
                    | r::Scan::WithRef(_)
                    | r::Scan::Join(_)
                    | r::Scan::Table(_)
                    | r::Scan::RelationArgument(_)
            ) {
                filters.clear();
            }
            pending.extend(inputs.iter().rev().map(|input| (*input, filters.clone())));
        }
        Ok(NormalizedSources {
            reads_base: sources
                .get(&self.root)
                .is_some_and(|value| value.reads_base),
            rejected_cross_join,
        })
    }
}

fn key(scan: &r::Scan, namespace: usize) -> ScanKey {
    (namespace, std::ptr::from_ref(scan) as usize)
}

fn origins(
    columns: impl Iterator<Item = Column>,
    aliases: &HashMap<Column, Vec<Column>>,
) -> Vec<Column> {
    let mut pending: Vec<_> = columns.collect();
    let mut reached = HashSet::new();
    let mut output = Vec::new();
    while let Some(column) = pending.pop() {
        if !reached.insert(column) {
            continue;
        }
        if let Some(inputs) = aliases.get(&column) {
            pending.extend(inputs);
        } else {
            output.push(column);
        }
    }
    output.sort_unstable();
    output
}

fn predicate(
    expression: &r::Expr,
    catalog: Option<&dyn crate::Catalog>,
) -> Result<crate::catalog::MaterializedViewPredicate> {
    if let Some(catalog) = catalog
        && let Some(value) = catalog
            .materialized_view_predicate(expression)
            .map_err(|error| match error {
                crate::catalog::CatalogError::Failed(failure) => {
                    Error::from_catalog_failure(None, failure)
                }
                crate::catalog::CatalogError::NotFound => Error::catalog_failure(
                    None,
                    "The materialized view predicate evaluator was not found",
                ),
            })?
    {
        return Ok(value);
    }
    let value = crate::analyzer::folded_constant(expression).and_then(|value| match &*value {
        r::Value::Bool(value) => Some(Some(*value)),
        r::Value::Null => Some(None),
        _ => None,
    });
    let columns = Node::Expr(expression)
        .descendants()
        .filter_map(|node| match node {
            Node::Expr(r::Expr::ColumnRef { column, .. }) => Some(column.id),
            _ => None,
        })
        .collect();
    Ok(crate::catalog::MaterializedViewPredicate { value, columns })
}
