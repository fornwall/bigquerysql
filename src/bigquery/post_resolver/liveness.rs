use super::*;
use crate::resolved::visit::Node;
use std::collections::{HashMap, HashSet};

/// Where an expression is computed: the columns and `WITH` entries it is part of.
pub(super) struct Location<'a> {
    computed_columns: Vec<usize>,
    project_columns: Vec<usize>,
    analytic_columns: Vec<usize>,
    analytic_is_local: bool,
    with_entries: Vec<&'a str>,
}

impl<'a> Location<'a> {
    pub(super) fn of(ancestors: &[Node<'a>]) -> Self {
        Location {
            analytic_is_local: ancestors.iter().all(|node| match node {
                Node::WithEntry(_) | Node::Expr(r::Expr::SubqueryExpr(_)) => false,
                Node::Scan(scan) => matches!(
                    scan,
                    r::Scan::Project(_)
                        | r::Scan::Filter(_)
                        | r::Scan::OrderBy(_)
                        | r::Scan::LimitOffset(_)
                        | r::Scan::Analytic(_)
                ),
                _ => true,
            }),
            project_columns: ancestors
                .windows(2)
                .filter_map(|pair| match pair {
                    [
                        Node::Scan(r::Scan::Project(_)),
                        Node::ComputedColumn(computed),
                    ] => Some(computed.column.id),
                    _ => None,
                })
                .collect(),
            analytic_columns: ancestors
                .windows(2)
                .filter_map(|pair| match pair {
                    [
                        Node::AnalyticFunctionGroup(_),
                        Node::ComputedColumn(computed),
                    ] => Some(computed.column.id),
                    _ => None,
                })
                .collect(),
            computed_columns: (ancestors.iter().enumerate())
                .filter_map(|(at, node)| match node {
                    Node::ComputedColumn(computed) => Some((at, computed.column.id)),
                    _ => None,
                })
                .filter(|&(at, column)| !is_the_value_of_a_subquery(&ancestors[..at], column))
                .map(|(_, column)| column)
                .collect(),
            with_entries: enclosing_with_entries(ancestors),
        }
    }

    pub(super) fn is_in_a_with_entry(&self) -> bool {
        !self.with_entries.is_empty()
    }
}

/// Whether the innermost of `ancestors` that is an expression is a subquery whose value is `column`,
/// which is read where the subquery is.
fn is_the_value_of_a_subquery(ancestors: &[Node<'_>], column: usize) -> bool {
    let expr = ancestors.iter().rev().find_map(|node| node.as_expr());
    matches!(expr, Some(r::Expr::SubqueryExpr(subquery))
        if subquery.subquery_type != r::SubqueryType::Exists
            && subquery.subquery.column_list().iter().any(|output| output.id == column))
}

fn enclosing_with_entries<'a>(ancestors: &[Node<'a>]) -> Vec<&'a str> {
    ancestors
        .iter()
        .filter_map(|node| match node {
            Node::WithEntry(entry) => Some(entry.name.as_str()),
            _ => None,
        })
        .collect()
}

#[derive(Default)]
pub(super) struct Reads<'a> {
    with_entries: Vec<&'a r::WithEntry>,
    with_refs: Vec<(&'a r::WithRefScan, Vec<&'a str>)>,
    set_operations: Vec<&'a r::SetOperationScan>,
    subquery_outputs: Vec<usize>,
    untracked_column_flow: bool,
    has_analytic_scan: bool,
}

impl<'a> Reads<'a> {
    pub(super) fn walk(
        stmt: &'a r::Statement,
        mut on_exit: impl FnMut(Node<'a>, &[Node<'a>]),
    ) -> Self {
        let mut reads = Reads::default();
        let mut stack = vec![(Node::Statement(stmt), false)];
        let mut ancestors = Vec::new();
        let mut children = Vec::new();
        while let Some((node, leaving)) = stack.pop() {
            if leaving {
                ancestors.pop();
                on_exit(node, &ancestors);
            } else {
                reads.observe(node, &ancestors);
                stack.push((node, true));
                ancestors.push(node);
                push_children_except_options(node, &mut children);
                stack.extend(children.drain(..).rev().map(|child| (child, false)));
            }
        }
        reads
    }

    fn observe(&mut self, node: Node<'a>, ancestors: &[Node<'a>]) {
        if let Node::Scan(scan) = node {
            self.has_analytic_scan |= matches!(scan, r::Scan::Analytic(_));
            self.untracked_column_flow |= !matches!(
                scan,
                r::Scan::SingleRow
                    | r::Scan::Table(_)
                    | r::Scan::Project(_)
                    | r::Scan::Filter(_)
                    | r::Scan::OrderBy(_)
                    | r::Scan::LimitOffset(_)
                    | r::Scan::Join(_)
                    | r::Scan::Array(_)
                    | r::Scan::With(_)
                    | r::Scan::WithRef(_)
                    | r::Scan::SetOperation(_)
                    | r::Scan::Analytic(_)
            );
        }
        match node {
            Node::Expr(r::Expr::SubqueryExpr(subquery))
                if subquery.subquery_type != r::SubqueryType::Exists =>
            {
                self.subquery_outputs.extend(
                    subquery
                        .subquery
                        .column_list()
                        .iter()
                        .map(|column| column.id),
                );
            }
            Node::WithEntry(entry) => self.with_entries.push(entry),
            Node::Scan(r::Scan::WithRef(with_ref)) => self
                .with_refs
                .push((with_ref, enclosing_with_entries(ancestors))),
            Node::Scan(r::Scan::SetOperation(set_operation)) => {
                self.set_operations.push(set_operation);
            }
            _ => {}
        }
    }

    pub(super) fn liveness(&self, stmt: &'a r::Statement) -> Liveness<'a> {
        let mut entries = HashMap::new();
        let unique_entries = self
            .with_entries
            .iter()
            .all(|entry| entries.insert(entry.name.as_str(), *entry).is_none());
        let mut with_columns = ColumnFlow::new();
        if unique_entries {
            for (with_ref, _) in &self.with_refs {
                if let Some(entry) = entries.get(with_ref.with_query_name.as_str()) {
                    add_positional_flow(
                        &mut with_columns,
                        &with_ref.column_list,
                        entry.subquery.column_list(),
                    );
                }
            }
        }
        let mut set_columns = ColumnFlow::new();
        for set_operation in &self.set_operations {
            if set_operation.column_match_mode == r::SetOperationColumnMatchMode::ByPosition {
                for item in &set_operation.input_item_list {
                    add_positional_flow(
                        &mut set_columns,
                        &set_operation.column_list,
                        &item.output_column_list,
                    );
                }
            }
        }
        let mut reached = crate::analyzer::ColumnIdSet::default();
        crate::analyzer::referenced_column_ids(Node::Statement(stmt), &mut reached);
        let pending = reached.iter().collect();
        reach_columns(&mut reached, pending, &[&with_columns, &set_columns]);
        let mut may_read = reached.clone();
        let pending = self
            .subquery_outputs
            .iter()
            .copied()
            .chain(self.set_operations.iter().flat_map(|set_operation| {
                set_operation
                    .input_item_list
                    .iter()
                    .flat_map(|item| item.output_column_list.iter().map(|column| column.id))
            }))
            .filter(|&column| may_read.insert(column))
            .collect();
        reach_columns(&mut may_read, pending, &[&with_columns]);
        Liveness {
            reached,
            may_read,
            has_analytic_scan: self.has_analytic_scan,
            complete_column_flow: unique_entries
                && !self.untracked_column_flow
                && self.with_refs.iter().all(|(with_ref, _)| {
                    entries
                        .get(with_ref.with_query_name.as_str())
                        .is_some_and(|entry| {
                            with_ref.column_list.len() == entry.subquery.column_list().len()
                        })
                }),
            live_entries: unique_entries.then(|| self.live_entries()),
        }
    }

    fn live_entries(&self) -> HashSet<&'a str> {
        let mut waiting: HashMap<&str, Vec<usize>> = HashMap::new();
        let mut remaining = Vec::with_capacity(self.with_refs.len());
        let mut live = HashSet::new();
        let mut pending = Vec::new();
        for (index, (with_ref, enclosing)) in self.with_refs.iter().enumerate() {
            remaining.push(enclosing.len());
            for &name in enclosing {
                waiting.entry(name).or_default().push(index);
            }
            let target = with_ref.with_query_name.as_str();
            if enclosing.is_empty() && live.insert(target) {
                pending.push(target);
            }
        }
        while let Some(name) = pending.pop() {
            for &index in waiting.get(name).into_iter().flatten() {
                #[cfg(test)]
                tests::record_dependency_visit();
                remaining[index] -= 1;
                let target = self.with_refs[index].0.with_query_name.as_str();
                if remaining[index] == 0 && live.insert(target) {
                    pending.push(target);
                }
            }
        }
        live
    }
}

pub(super) struct Liveness<'a> {
    reached: crate::analyzer::ColumnIdSet,
    may_read: crate::analyzer::ColumnIdSet,
    complete_column_flow: bool,
    has_analytic_scan: bool,
    live_entries: Option<HashSet<&'a str>>,
}

impl Liveness<'_> {
    pub(super) fn surely_ignores(&self, location: &Location<'_>) -> bool {
        self.live_entries.as_ref().is_some_and(|live| {
            location
                .with_entries
                .iter()
                .any(|name| !live.contains(name))
        }) || (self.complete_column_flow
            && (!self.has_analytic_scan || location.analytic_is_local)
            && (location
                .project_columns
                .iter()
                .any(|&id| !self.may_read.contains(id))
                || location
                    .analytic_columns
                    .iter()
                    .any(|&id| !self.may_read.contains(id))))
    }

    pub(super) fn surely_reads(&self, location: &Location<'_>) -> bool {
        let entries_live = match &self.live_entries {
            Some(live) => location.with_entries.iter().all(|name| live.contains(name)),
            None => location.with_entries.is_empty(),
        };
        entries_live
            && location
                .computed_columns
                .iter()
                .all(|&id| self.reached.contains(id))
    }
}

type ColumnFlow = HashMap<usize, Vec<usize>>;

fn add_positional_flow(
    flow: &mut ColumnFlow,
    outer: &[r::ResolvedColumn],
    inner: &[r::ResolvedColumn],
) {
    if outer.len() != inner.len() {
        return;
    }
    for (outer, inner) in outer.iter().zip(inner) {
        flow.entry(outer.id).or_default().push(inner.id);
    }
}

fn reach_columns(
    reached: &mut crate::analyzer::ColumnIdSet,
    mut pending: Vec<usize>,
    flows: &[&ColumnFlow],
) {
    while let Some(column) = pending.pop() {
        for flow in flows {
            for &target in flow.get(&column).into_iter().flatten() {
                #[cfg(test)]
                tests::record_dependency_visit();
                if reached.insert(target) {
                    pending.push(target);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::function::{BuiltinFunction, Function};
    use std::cell::Cell;

    thread_local! {
        static DEPENDENCY_VISITS: Cell<usize> = const { Cell::new(0) };
    }

    pub(super) fn record_dependency_visit() {
        DEPENDENCY_VISITS.with(|visits| visits.set(visits.get() + 1));
    }

    fn columns(ids: &[usize]) -> Vec<r::ResolvedColumn> {
        ids.iter()
            .map(|&id| r::ResolvedColumn::new(id, "t", format!("c{id}"), Type::Int64))
            .collect()
    }

    fn project(ids: &[usize]) -> r::Scan {
        let columns = columns(ids);
        crate::analyzer::project_scan(
            r::Scan::SingleRow,
            columns
                .iter()
                .map(|column| r::ComputedColumn {
                    column: column.clone(),
                    expr: r::Expr::int64_literal(0),
                })
                .collect(),
            columns,
        )
    }

    fn statement(ids: &[usize]) -> r::Statement {
        r::Statement::Query(r::QueryStmt {
            hint_list: Vec::new(),
            output_columns: columns(ids)
                .into_iter()
                .map(|column| r::OutputColumn {
                    name: column.name.clone(),
                    column,
                })
                .collect(),
            is_value_table: false,
            query: project(ids),
        })
    }

    fn with_reference(name: &str, ids: &[usize]) -> r::WithRefScan {
        r::WithRefScan {
            hint_list: Vec::new(),
            with_query_name: name.to_owned(),
            column_list: columns(ids),
            node_source: None,
        }
    }

    fn entry(name: &str, ids: &[usize]) -> r::WithEntry {
        r::WithEntry {
            name: name.to_owned(),
            subquery: project(ids),
        }
    }

    fn set_operation(
        output: usize,
        inputs: &[usize],
        column_match_mode: r::SetOperationColumnMatchMode,
    ) -> r::SetOperationScan {
        r::SetOperationScan {
            hint_list: Vec::new(),
            op_type: r::SetOperationType::UnionAll,
            column_match_mode,
            column_propagation_mode: ast::ColumnPropagationMode::Strict,
            input_item_list: inputs
                .iter()
                .map(|&id| r::SetOperationItem {
                    scan: r::ScanSpine::new(project(&[id])),
                    output_column_list: columns(&[id]),
                })
                .collect(),
            column_list: columns(&[output]),
        }
    }

    #[test]
    fn reverse_with_dependency_chains_visit_a_linear_number_of_edges() {
        std::thread::Builder::new()
            .stack_size(crate::REQUIRED_STACK_SIZE)
            .spawn(|| {
                for count in [16, 64, 256] {
                    let mut sql = "WITH q0 AS (SELECT 1 AS x)".to_owned();
                    for index in 1..count {
                        sql.push_str(&format!(", q{index} AS (SELECT * FROM q{})", index - 1));
                    }
                    sql.push_str(&format!(" SELECT * FROM q{}", count - 1));
                    let analysis = crate::analyze(&sql, &crate::SimpleCatalog::new()).unwrap();
                    let stmt = analysis.statement();
                    let mut reads = Reads::walk(stmt, |_, _| {});
                    assert_eq!(reads.with_entries.len(), count);
                    assert_eq!(reads.with_refs.len(), count);
                    DEPENDENCY_VISITS.with(|visits| visits.set(0));
                    let live = reads.liveness(stmt);
                    let visits = DEPENDENCY_VISITS.with(Cell::get);
                    assert_eq!(live.live_entries.as_ref().unwrap().len(), count);
                    for entry in &reads.with_entries {
                        for column in entry.subquery.column_list() {
                            assert!(live.reached.contains(column.id), "{}", entry.name);
                        }
                    }
                    assert_eq!(live.may_read, live.reached);
                    assert!(visits >= count, "the work counter missed the chain");
                    assert!(
                        visits <= 4 * count,
                        "{count} entries needed {visits} visits"
                    );
                    let r::Statement::Query(query) = stmt else {
                        unreachable!()
                    };
                    reads
                        .subquery_outputs
                        .extend(query.output_columns.iter().map(|output| output.column.id));
                    let no_proven_reads = statement(&[]);
                    DEPENDENCY_VISITS.with(|visits| visits.set(0));
                    let possible = reads.liveness(&no_proven_reads);
                    let visits = DEPENDENCY_VISITS.with(Cell::get);
                    assert_eq!(possible.reached, Default::default());
                    assert_eq!(possible.may_read, live.reached);
                    assert!(visits >= count, "the work counter missed possible reads");
                    assert!(
                        visits <= 4 * count,
                        "{count} possible reads needed {visits} visits"
                    );
                }
            })
            .unwrap()
            .join()
            .unwrap();
    }

    #[test]
    fn entry_liveness_requires_every_enclosing_name_and_a_seed_for_cycles() {
        let dependencies: &[(&str, &[&str])] = &[
            ("leaf", &["outer", "inner"]),
            ("inner", &["outer"]),
            ("seeded_left", &["seeded_right"]),
            ("seeded_right", &["seeded_left"]),
            ("dead_left", &["dead_right"]),
            ("dead_right", &["dead_left"]),
            ("repeated", &["outer", "outer"]),
            ("blocked", &["outer", "missing"]),
            ("outer", &[]),
            ("outer", &[]),
            ("seeded_right", &[]),
        ];
        let references: Vec<_> = dependencies
            .iter()
            .map(|(name, _)| with_reference(name, &[]))
            .collect();
        let reads = Reads {
            with_refs: references
                .iter()
                .zip(dependencies)
                .map(|(reference, (_, enclosing))| (reference, enclosing.to_vec()))
                .collect(),
            ..Reads::default()
        };
        assert_eq!(
            reads.live_entries(),
            HashSet::from([
                "outer",
                "inner",
                "leaf",
                "seeded_left",
                "seeded_right",
                "repeated"
            ])
        );
    }

    #[test]
    fn reached_and_possible_reads_follow_their_distinct_column_flows() {
        let entries = [
            entry("a", &[10]),
            entry("b", &[20]),
            entry("c", &[30]),
            entry("d", &[40]),
            entry("e", &[50]),
        ];
        let references = [
            with_reference("a", &[2]),
            with_reference("b", &[3]),
            with_reference("c", &[11]),
            with_reference("d", &[30]),
            with_reference("e", &[13]),
        ];
        let sets = [
            set_operation(10, &[3], r::SetOperationColumnMatchMode::ByPosition),
            set_operation(1, &[2, 4], r::SetOperationColumnMatchMode::ByPosition),
            set_operation(5, &[11, 12], r::SetOperationColumnMatchMode::Corresponding),
        ];
        let reads = Reads {
            with_entries: entries.iter().collect(),
            with_refs: references
                .iter()
                .map(|reference| (reference, Vec::new()))
                .collect(),
            set_operations: sets.iter().collect(),
            subquery_outputs: vec![13],
            ..Reads::default()
        };
        let stmt = statement(&[1, 5]);
        let live = reads.liveness(&stmt);
        assert_eq!(live.reached, [1, 2, 3, 4, 5, 10, 20].into_iter().collect());
        assert_eq!(
            live.may_read,
            [1, 2, 3, 4, 5, 10, 11, 12, 13, 20, 30, 40, 50]
                .into_iter()
                .collect()
        );
        assert!(live.complete_column_flow);
    }

    #[test]
    fn column_cycles_and_diamonds_expand_each_reachable_source_once() {
        let flow = ColumnFlow::from([
            (1, vec![2, 3]),
            (2, vec![4]),
            (3, vec![4]),
            (4, vec![1, 4]),
            (5, vec![6]),
            (6, vec![5]),
        ]);
        let mut reached = [1].into_iter().collect();
        DEPENDENCY_VISITS.with(|visits| visits.set(0));
        reach_columns(&mut reached, vec![1], &[&flow]);
        assert_eq!(reached, [1, 2, 3, 4].into_iter().collect());
        assert_eq!(DEPENDENCY_VISITS.with(Cell::get), 6);
    }

    #[test]
    fn ambiguous_missing_and_mismatched_entries_preserve_conservative_liveness() {
        let entries = [entry("a", &[10]), entry("a", &[20])];
        let reference = with_reference("a", &[1]);
        let mismatched = with_reference("a", &[1, 2]);
        let missing = with_reference("missing", &[1]);
        let stmt = statement(&[1]);
        for (selected, reference, untracked) in [
            (&entries[..], &reference, false),
            (&entries[..1], &mismatched, false),
            (&entries[..1], &missing, false),
            (&entries[..1], &reference, true),
        ] {
            let reads = Reads {
                with_entries: selected.iter().collect(),
                with_refs: vec![(reference, Vec::new())],
                untracked_column_flow: untracked,
                ..Reads::default()
            };
            let live = reads.liveness(&stmt);
            assert!(!live.complete_column_flow);
            assert_eq!(live.live_entries.is_none(), selected.len() == 2);
            assert_eq!(live.reached.contains(10), untracked);
            assert!(!live.reached.contains(20));
            let location = Location {
                computed_columns: vec![99],
                project_columns: vec![99],
                analytic_columns: Vec::new(),
                analytic_is_local: true,
                with_entries: Vec::new(),
            };
            assert!(!live.surely_reads(&location));
            assert!(!live.surely_ignores(&location));
        }
    }

    #[test]
    fn analytic_column_ignorance_requires_a_local_flow_proof() {
        std::thread::Builder::new()
            .stack_size(crate::REQUIRED_STACK_SIZE)
            .spawn(|| {
                for (sql, ignored) in [
                    ("SELECT 1 FROM (SELECT IS_FIRST(1) OVER () AS f FROM UNNEST([1,2]))", true),
                    ("SELECT 1 FROM (SELECT IS_FIRST(1) OVER () AS f FROM UNNEST([1,2])) CROSS JOIN UNNEST([1])", false),
                    ("SELECT 1 FROM (WITH unused AS (SELECT 1 AS n) SELECT IS_FIRST(1) OVER () AS f FROM UNNEST([1,2]))", false),
                    ("WITH t AS (SELECT (SELECT IS_FIRST(1) OVER () FROM UNNEST([1])) AS k, 1 AS n) SELECT n FROM t", false),
                    ("SELECT 1 FROM (SELECT (SELECT KEYS.REWRAP_KEYSET('x', 'gcp-kms://projects/p/locations/l/keyRings/r/cryptoKeys/k', b'x') FROM UNNEST([1]) QUALIFY ROW_NUMBER() OVER () = 1) AS k)", false),
                ] {
                    let analysis = crate::analyze(sql, &crate::SimpleCatalog::new()).unwrap();
                    let statement = analysis.statement();
                    let mut locations = Vec::new();
                    let reads = Reads::walk(statement, |node, ancestors| {
                        let call = node.as_expr().is_some_and(|expr| match expr {
                            r::Expr::AnalyticFunctionCall(call) => call.function == Function::Builtin(BuiltinFunction::IsFirst),
                            r::Expr::FunctionCall { function, .. } => *function == Function::Builtin(BuiltinFunction::KeysRewrapKeyset),
                            _ => false,
                        });
                        if call {
                            locations.push(Location::of(ancestors));
                        }
                    });
                    assert_eq!(locations.len(), 1, "{sql}");
                    assert_eq!(reads.liveness(statement).surely_ignores(&locations[0]), ignored, "{sql}");
                }
            })
            .unwrap()
            .join()
            .unwrap();
    }
}
