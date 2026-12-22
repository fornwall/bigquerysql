use super::definition::Column;
use super::direct_aggregate_output_column;
use crate::Catalog;
use crate::analyzer::folded_constant;
use crate::bigquery::materialized_view_sources::source_name;
use crate::catalog::{MaterializedViewPredicate, evaluated_predicate};
use crate::error::Result;
use crate::function::{BuiltinFunction, Function};
use crate::resolved::{self as r, visit::Node};
use std::collections::{HashMap, HashSet, VecDeque};

/// A scan by the namespace of its columns and its address.
type ScanKey = (usize, usize);

pub(super) struct Normalized<'a> {
    root: ScanKey,
    order: Vec<ScanKey>,
    scans: HashMap<ScanKey, (&'a r::Scan, Vec<ScanKey>)>,
}

/// What is left to read of a scan once its constant predicates are applied.
#[derive(Clone, Copy, Default)]
struct Rows {
    is_empty: bool,
    reads_base: bool,
}

pub(super) struct NormalizedSources {
    pub(super) reads_base: bool,
    pub(super) has_unfiltered_cross_join: bool,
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
        if self.scans.insert(scan_key, (scan, inputs)).is_none() {
            self.order.push(scan_key);
        }
    }

    /// Records that `scan` returns the rows of `input` instead of those of its child scans.
    pub(super) fn input(
        &mut self,
        scan: &'a r::Scan,
        namespace: usize,
        input: &r::Scan,
        input_namespace: usize,
    ) {
        let input = key(input, input_namespace);
        self.scans.insert(key(scan, namespace), (scan, vec![input]));
    }

    pub(super) fn sources(
        &self,
        catalog: &dyn Catalog,
        aliases: &HashMap<Column, Vec<Column>>,
    ) -> Result<NormalizedSources> {
        let predicates = self.predicates(catalog)?;
        Ok(NormalizedSources {
            reads_base: self.reads_base(&predicates),
            has_unfiltered_cross_join: self.has_unfiltered_cross_join(&predicates, aliases),
        })
    }

    /// The first table that a walk of the plan level by level meets a second time. Each scan is a
    /// level of its own but a projection that computes nothing (dry runs of 2026-12-22).
    pub(super) fn first_repeated_table(&self, catalog: &dyn Catalog) -> Option<String> {
        let mut tables = HashSet::new();
        let mut visits = HashMap::new();
        let mut pending = VecDeque::from([self.root]);
        while let Some(mut scan_key) = pending.pop_front() {
            while let Some((scan, inputs)) = self.scans.get(&scan_key)
                && adds_no_level(scan)
                && let [input] = inputs[..]
            {
                scan_key = input;
            }
            let visits = visits.entry(scan_key).or_insert(0);
            *visits += 1;
            // A third visit repeats no table that the second did not.
            let Some((scan, inputs)) = self.scans.get(&scan_key).filter(|_| *visits < 3) else {
                continue;
            };
            if let r::Scan::Table(table) = scan
                && inputs.is_empty()
                && let repeated @ Some(_) = tables.replace(source_name(catalog, &*table.table))
            {
                return repeated;
            }
            pending.extend(inputs);
        }
        None
    }

    /// The conjuncts of each filter and join condition.
    fn predicates(&self, catalog: &dyn Catalog) -> Result<Predicates> {
        let mut predicates = HashMap::new();
        for scan_key in &self.order {
            let condition = match self.scans[scan_key].0 {
                r::Scan::Filter(filter) => Some(&filter.predicate),
                r::Scan::Join(join) => join.join_expr.as_ref(),
                _ => None,
            };
            let mut parts = Vec::from_iter(condition);
            let mut conjuncts = Vec::new();
            while let Some(part) = parts.pop() {
                if let r::Expr::FunctionCall {
                    function: Function::Builtin(BuiltinFunction::InternalAnd),
                    args,
                    ..
                } = part
                {
                    parts.extend(args.iter().rev());
                } else {
                    conjuncts.push(predicate(part, catalog)?);
                }
            }
            predicates.insert(*scan_key, conjuncts);
        }
        Ok(predicates)
    }

    fn reads_base(&self, predicates: &Predicates) -> bool {
        let mut known: HashMap<ScanKey, Rows> = HashMap::new();
        let mut pending = vec![(self.root, false)];
        while let Some((scan_key, exiting)) = pending.pop() {
            if known.contains_key(&scan_key) {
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
            let input = |at: usize| {
                let rows = inputs.get(at).and_then(|input| known.get(input));
                rows.copied().unwrap_or_default()
            };
            let is_empty = |at: usize| input(at).is_empty;
            let all_are_empty = || (0..inputs.len()).all(is_empty);
            let any_is_empty = || (0..inputs.len()).any(is_empty);
            let is_never_true = predicates.get(&scan_key).is_some_and(|conjuncts| {
                let mut values = conjuncts.iter().map(|conjunct| conjunct.value);
                values.any(|value| matches!(value, Some(None | Some(false))))
            });
            let is_empty = match scan {
                r::Scan::Filter(_) => is_never_true || is_empty(0),
                r::Scan::Join(join) => match join.join_type {
                    r::JoinType::Inner => is_never_true || any_is_empty(),
                    r::JoinType::Left => is_empty(0),
                    r::JoinType::Right => is_empty(1),
                    r::JoinType::Full => all_are_empty(),
                },
                r::Scan::SetOperation(set) => match set.op_type {
                    r::SetOperationType::UnionAll | r::SetOperationType::UnionDistinct => {
                        all_are_empty()
                    }
                    r::SetOperationType::IntersectAll | r::SetOperationType::IntersectDistinct => {
                        any_is_empty()
                    }
                    r::SetOperationType::ExceptAll | r::SetOperationType::ExceptDistinct => {
                        is_empty(0)
                    }
                },
                r::Scan::Aggregate(aggregate) if aggregate.base.group_by_list.is_empty() => false,
                _ => is_empty(0),
            };
            let reads_base = matches!(scan, r::Scan::Table(_)) && inputs.is_empty()
                || (0..inputs.len()).any(|at| input(at).reads_base);
            let rows = Rows {
                is_empty,
                reads_base: reads_base && !is_empty,
            };
            known.insert(scan_key, rows);
        }
        known.get(&self.root).is_some_and(|rows| rows.reads_base)
    }

    /// Whether an inner join lacks a predicate, its own or a filter's above it, that reads columns
    /// of both sides.
    fn has_unfiltered_cross_join(
        &self,
        predicates: &Predicates,
        aliases: &HashMap<Column, Vec<Column>>,
    ) -> bool {
        let mut pending = vec![(self.root, Vec::<Vec<Column>>::new())];
        let mut visited = HashSet::new();
        while let Some((scan_key, mut filters)) = pending.pop() {
            if !visited.insert((scan_key, filters.clone())) {
                continue;
            }
            let Some((scan, inputs)) = self.scans.get(&scan_key) else {
                continue;
            };
            let conjuncts = predicates.get(&scan_key).into_iter().flatten();
            let own = conjuncts.map(|conjunct| origins(scan_key.0, &conjunct.columns, aliases));
            match scan {
                r::Scan::Filter(_) => filters.extend(own),
                r::Scan::Join(join) if join.join_type == r::JoinType::Inner => {
                    let side = |scan: &r::Scan| {
                        let columns = scan.column_list().iter().map(|column| column.id);
                        origins(scan_key.0, &Vec::from_iter(columns), aliases)
                    };
                    let (left, right) = (side(&join.left), side(&join.right));
                    let joins = |columns: &[Column]| {
                        columns.iter().any(|column| left.contains(column))
                            && columns.iter().any(|column| right.contains(column))
                    };
                    if !filters.iter().any(|columns| joins(columns))
                        && !own.into_iter().any(|columns| joins(&columns))
                    {
                        return true;
                    }
                }
                r::Scan::Join(_)
                | r::Scan::Project(_)
                | r::Scan::With(_)
                | r::Scan::WithRef(_)
                | r::Scan::Table(_)
                | r::Scan::RelationArgument(_) => {}
                _ => filters.clear(),
            }
            pending.extend(inputs.iter().rev().map(|input| (*input, filters.clone())));
        }
        false
    }
}

fn adds_no_level(scan: &r::Scan) -> bool {
    match scan {
        r::Scan::With(_) => true,
        r::Scan::Project(project) => (project.exprs.iter())
            .all(|computed| direct_aggregate_output_column(&computed.expr).is_some()),
        _ => false,
    }
}

type Predicates = HashMap<ScanKey, Vec<MaterializedViewPredicate>>;

fn key(scan: &r::Scan, namespace: usize) -> ScanKey {
    (namespace, std::ptr::from_ref(scan) as usize)
}

/// The columns that `columns` of `namespace` are copies of.
fn origins(
    namespace: usize,
    columns: &[usize],
    aliases: &HashMap<Column, Vec<Column>>,
) -> Vec<Column> {
    let mut pending: Vec<Column> = columns.iter().map(|column| (namespace, *column)).collect();
    let mut reached = HashSet::new();
    let mut output = Vec::new();
    while let Some(column) = pending.pop() {
        if !reached.insert(column) {
            continue;
        }
        match aliases.get(&column) {
            Some(inputs) => pending.extend(inputs),
            None => output.push(column),
        }
    }
    output.sort_unstable();
    output
}

fn predicate(expression: &r::Expr, catalog: &dyn Catalog) -> Result<MaterializedViewPredicate> {
    if let Some(value) = evaluated_predicate(catalog, expression)? {
        return Ok(value);
    }
    let value = folded_constant(expression).and_then(|value| match &*value {
        r::Value::Bool(value) => Some(Some(*value)),
        r::Value::Null => Some(None),
        _ => None,
    });
    let nodes = Node::Expr(expression).descendants();
    let columns = nodes.filter_map(|node| match node.as_expr()? {
        r::Expr::ColumnRef { column, .. } => Some(column.id),
        _ => None,
    });
    Ok(MaterializedViewPredicate {
        value,
        columns: columns.collect(),
    })
}
