//! The query of a materialized view as BigQuery reads it to refresh the view.

use super::*;
use crate::Catalog;
use crate::analyzer::ColumnIdSet;
use crate::bigquery::materialized_view_sources::Sources;
use crate::catalog::{ConstantEvaluation, ConstantEvaluator, evaluated_constant};
use std::iter;

/// A scan of the query, or of a view or `WITH` entry that it reads.
pub(super) struct Step<'a> {
    pub(super) scan: &'a r::Scan,
    pub(super) place: Place,
}

#[derive(Clone, Copy, Default)]
pub(super) struct Place {
    parent: Option<usize>,
    /// The view or function in whose body it is, 0 for the materialized view itself.
    body: usize,
    /// How many scans that compute something are above it.
    level: usize,
    pub(super) in_subquery: bool,
    read_by: Reader,
}

/// What reads the output of a scan, where a later variant counts before an earlier one.
#[derive(Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord)]
enum Reader {
    #[default]
    View,
    /// A filter, a join, an `UNNEST` or a set operation.
    Relation,
    Projection,
    /// The projection that computes the output of the view.
    Output,
    Aggregation,
}

impl Step<'_> {
    /// Why BigQuery does not support what reads the output of the aggregation.
    pub(super) fn unsupported_reader(&self) -> Option<Refusal> {
        match self.place.read_by {
            Reader::View => None,
            Reader::Relation => Some((17, TRANSFORMED_AGGREGATE_OUTPUT.into())),
            Reader::Output => Some((5, TRANSFORMED_AGGREGATE_OUTPUT.into())),
            Reader::Projection => Some((7, TRANSFORMED_AGGREGATE_OUTPUT.into())),
            Reader::Aggregation => Some((19, UNSUPPORTED_FEATURE.into())),
        }
    }
}

/// The query of a materialized view, with each view and `WITH` entry in place of its name.
pub(super) struct Plan<'a> {
    /// The scans, each before those that it reads.
    pub(super) steps: Vec<Step<'a>>,
    /// The expressions of the scans and of the functions that they call.
    pub(super) exprs: Vec<&'a r::Expr>,
    /// The number of each column that is a copy, with that of the column it copies.
    copies: Vec<(usize, usize)>,
    /// How many bodies may have columns, that of the materialized view included.
    bodies: usize,
}

impl<'a> Plan<'a> {
    pub(super) fn of(query: &'a r::Scan, sources: &'a Sources<'_>) -> Result<Self> {
        let mut plan = Plan {
            steps: Vec::new(),
            exprs: Vec::new(),
            copies: Vec::new(),
            bodies: sources.body_count() + 1,
        };
        let mut with_entries = Vec::new();
        // Two visits show that a body repeats its tables, and a third would find nothing else.
        let mut visited = Vec::new();
        let mut enters = |body: usize| {
            let enters = visited.iter().filter(|it| **it == body).count() < 2;
            visited.push(body);
            enters
        };
        let mut pending = vec![(Node::Scan(query), Place::default())];
        let mut children = Vec::new();
        while let Some((node, mut place)) = pending.pop() {
            match node {
                Node::Scan(r::Scan::With(with)) => {
                    let entries = with.entries.iter();
                    with_entries.extend(entries.map(|entry| (place.body, entry)));
                    pending.push((Node::Scan(&with.query), place));
                    continue;
                }
                Node::Scan(scan) => {
                    plan.steps.push(Step { scan, place });
                    place.parent = Some(plan.steps.len() - 1);
                    place.level += 1;
                    for computed in computed_columns(scan) {
                        let input = copied_column(&computed.expr);
                        plan.copy(place, place, input.map(|input| (&computed.column, input)));
                    }
                    match scan {
                        r::Scan::WithRef(reference) => {
                            let mut entries = with_entries.iter().rev();
                            if let Some((_, entry)) = entries.find(|(body, entry)| {
                                *body == place.body && entry.name == reference.with_query_name
                            }) {
                                let read = entry.subquery.column_list();
                                plan.copy(place, place, reference.column_list.iter().zip(read));
                                if enters(std::ptr::from_ref(*entry) as usize) {
                                    pending.push((Node::Scan(&entry.subquery), place));
                                }
                            }
                        }
                        r::Scan::Table(table) => {
                            let name = table.table.full_name();
                            if let Some((at, body)) = sources.view(&name) {
                                let S::Query(view) = body.statement() else {
                                    return Err(Error::unsupported(
                                        "a stored view body that is not a resolved query",
                                    ));
                                };
                                let inside = Place {
                                    body: at + 1,
                                    ..place
                                };
                                let columns =
                                    table.column_list.iter().zip(&table.column_index_list);
                                let columns = columns.filter_map(|(copy, at)| {
                                    Some((copy, &view.output_columns.get(*at)?.column))
                                });
                                plan.copy(place, inside, columns);
                                if enters(std::ptr::from_ref(view) as usize) {
                                    pending.push((Node::Scan(&view.query), inside));
                                }
                            }
                            // BigQuery lets the time of a snapshot call what the query may not.
                            continue;
                        }
                        r::Scan::Project(project) => {
                            let mut exprs = project.exprs.iter().map(|computed| &computed.expr);
                            if exprs.all(|expr| copied_column(expr).is_some()) {
                                place.level -= 1;
                            } else if place.level == 1 {
                                place.read_by = Reader::Output;
                            } else if !place.in_subquery {
                                place.read_by = place.read_by.max(Reader::Projection);
                            }
                        }
                        r::Scan::SetOperation(set) => {
                            for input in &set.input_item_list {
                                let columns = set.column_list.iter().zip(&input.output_column_list);
                                plan.copy(place, place, columns);
                            }
                            // BigQuery groups the rows of a `UNION ALL` by all columns.
                            place.read_by = match set.op_type {
                                r::SetOperationType::UnionDistinct => Reader::Aggregation,
                                _ => place.read_by.max(Reader::Relation),
                            };
                        }
                        r::Scan::Filter(_)
                        | r::Scan::Join(_)
                        | r::Scan::Array(_)
                        | r::Scan::Unpivot(_) => {
                            place.read_by = place.read_by.max(Reader::Relation);
                        }
                        r::Scan::Aggregate(_) | r::Scan::Pivot(_) | r::Scan::MatchRecognize(_) => {
                            place.read_by = Reader::Aggregation;
                        }
                        r::Scan::SingleRow
                        | r::Scan::OrderBy(_)
                        | r::Scan::LimitOffset(_)
                        | r::Scan::Analytic(_)
                        | r::Scan::Sample(_) => {}
                        _ => {
                            return Err(Error::unsupported(
                                "a materialized view that reads a graph, a recursive query or a \
                                 private aggregation",
                            ));
                        }
                    }
                }
                Node::Expr(expr) => {
                    plan.exprs.push(expr);
                    if matches!(expr, r::Expr::SubqueryExpr(_)) {
                        place.read_by = Reader::View;
                        place.in_subquery = true;
                    }
                    if let Some(function) = expr.user_defined_function()
                        && let Some(body) = &function.resolved_body
                        && let Some(at) = sources.function(function)
                        && enters(std::ptr::from_ref(&body.expr) as usize)
                    {
                        let inside = Place {
                            body: at + 1,
                            ..place
                        };
                        pending.extend(body.nodes().rev().map(|node| (node, inside)));
                    }
                }
                _ => {}
            }
            node.children(&mut children);
            // What a scan computes comes before its inputs.
            for is_input in [true, false] {
                let children = children.iter().rev();
                let children = children.filter(|it| matches!(it, Node::Scan(_)) == is_input);
                pending.extend(children.map(|child| (*child, place)));
            }
            children.clear();
        }
        Ok(plan)
    }

    fn copy<'c>(
        &mut self,
        to: Place,
        from: Place,
        columns: impl IntoIterator<Item = (&'c r::ResolvedColumn, &'c r::ResolvedColumn)>,
    ) {
        for (copy, column) in columns {
            let columns = (self.column(to, copy.id), self.column(from, column.id));
            self.copies.push(columns);
        }
    }

    /// The number of the column `id` at `place` among the columns of all bodies.
    pub(super) fn column(&self, place: Place, id: usize) -> usize {
        id * self.bodies + place.body
    }

    pub(super) fn has(&self, is: fn(&r::Scan) -> bool) -> bool {
        self.steps.iter().any(|step| is(step.scan))
    }

    pub(super) fn is_copy(&self, column: usize) -> bool {
        self.copies.iter().any(|(copy, _)| *copy == column)
    }

    /// The columns that are `NULL` in the rows for which a left join finds no match.
    pub(super) fn outer_joined_columns(&self) -> impl Iterator<Item = usize> {
        self.steps.iter().flat_map(|step| {
            let right = match step.scan {
                r::Scan::Join(join) if join.join_type == r::JoinType::Left => {
                    join.right.column_list()
                }
                _ => &[],
            };
            right
                .iter()
                .map(|column| self.column(step.place, column.id))
        })
    }

    /// Whether `column` of the materialized view holds the result of an aggregate function.
    pub(super) fn is_aggregated(&self, column: &r::ResolvedColumn) -> bool {
        let origins = self.origins(Place::default(), &mut iter::once(column.id));
        self.steps.iter().any(|step| {
            let is_read =
                |column: &r::ResolvedColumn| origins.contains(self.column(step.place, column.id));
            match step.scan {
                r::Scan::Aggregate(aggregate) => {
                    (aggregate.base.aggregate_list.iter()).any(|computed| is_read(&computed.column))
                }
                r::Scan::Pivot(pivot) => {
                    (pivot.pivot_column_list.iter()).any(|pivoted| is_read(&pivoted.column))
                }
                _ => false,
            }
        })
    }

    /// The numbers of the columns `ids` at `place` and of those that they are copies of.
    pub(super) fn origins(
        &self,
        place: Place,
        ids: &mut dyn Iterator<Item = usize>,
    ) -> ColumnIdSet {
        let mut origins: ColumnIdSet = ids.map(|id| self.column(place, id)).collect();
        // Most copies come before those of the column that they copy.
        let mut is_complete = false;
        while !is_complete {
            is_complete = true;
            for (copy, column) in &self.copies {
                if origins.contains(*copy) && origins.insert(*column) {
                    is_complete = false;
                }
            }
        }
        origins
    }

    /// The tables that the query reads, in views too, each with its level.
    pub(super) fn base_tables(&self, sources: &Sources<'_>) -> Vec<(usize, String)> {
        let tables = self.steps.iter().filter_map(|step| match step.scan {
            r::Scan::Table(table) => Some((step.place.level, table.table.full_name())),
            _ => None,
        });
        tables
            .filter(|(_, name)| sources.view(name).is_none())
            .collect()
    }

    pub(super) fn hidden_grouping_key(&self, outputs: &[r::OutputColumn]) -> Result<()> {
        let mut outputs = outputs.iter().map(|output| output.column.id);
        let outputs = self.origins(Place::default(), &mut outputs);
        for Step { scan, place } in &self.steps {
            let keys: Vec<&r::ResolvedColumn> = match scan {
                r::Scan::Project(_) => continue,
                r::Scan::SetOperation(set) if set.op_type == r::SetOperationType::UnionDistinct => {
                    set.column_list.iter().collect()
                }
                _ => computed_columns(scan)
                    .iter()
                    .map(|key| &key.column)
                    .collect(),
            };
            let is_hidden =
                |key: &&r::ResolvedColumn| !outputs.contains(self.column(*place, key.id));
            if let Some(index) = keys.iter().position(is_hidden) {
                let (key, keys) = (index + 1, keys.len());
                reject!("Grouping key {key} of {keys} is not an output column.");
            }
        }
        Ok(())
    }

    /// The conjuncts of each filter and join condition, by its step.
    pub(super) fn conjuncts(&self, catalog: &dyn Catalog) -> Result<Conjuncts> {
        let mut conjuncts = vec![Vec::new(); self.steps.len()];
        for (step, conjuncts) in self.steps.iter().zip(&mut conjuncts) {
            let mut parts = Vec::from_iter(match step.scan {
                r::Scan::Filter(filter) => Some(&filter.predicate),
                r::Scan::Join(join) => join.join_expr.as_ref(),
                _ => None,
            });
            while let Some(part) = parts.pop() {
                match part.as_builtin_call() {
                    Some((B::InternalAnd, args)) => parts.extend(args),
                    _ => conjuncts.push(Predicate::of(part, catalog)?),
                }
            }
        }
        Ok(conjuncts)
    }

    /// Whether BigQuery still reads a table once it has dropped what a constant condition leaves
    /// without rows.
    pub(super) fn reads_a_table(&self, conjuncts: &Conjuncts) -> bool {
        // Of each scan, whether each of its inputs is empty, the last first, and any reads a table.
        let mut inputs = vec![(Vec::new(), false); self.steps.len() + 1];
        for (at, step) in self.steps.iter().enumerate().rev() {
            let (empty, reads_a_table) = std::mem::take(&mut inputs[at + 1]);
            let mut values = conjuncts[at].iter().map(|conjunct| conjunct.value);
            let is_never_true = values.any(|value| matches!(value, Some(None | Some(false))));
            let is_empty = match step.scan {
                r::Scan::Join(join) if join.join_type == r::JoinType::Inner => {
                    is_never_true || empty.contains(&true)
                }
                r::Scan::Filter(_) => is_never_true || empty.contains(&true),
                r::Scan::SetOperation(_) => !empty.contains(&false),
                r::Scan::Aggregate(aggregate) if aggregate.base.group_by_list.is_empty() => false,
                _ => empty.last() == Some(&true),
            };
            let is_a_table = matches!(step.scan, r::Scan::Table(_)) && empty.is_empty();
            let above = &mut inputs[step.place.parent.map_or(0, |parent| parent + 1)];
            above.0.push(is_empty);
            above.1 |= !is_empty && (is_a_table || reads_a_table);
        }
        inputs[0].1
    }

    /// Whether an inner join lacks a condition, its own or a filter's above it, that reads columns
    /// of both sides.
    pub(super) fn has_an_unfiltered_cross_join(&self, conjuncts: &Conjuncts) -> bool {
        (0..self.steps.len()).any(|join_at| {
            let Step { scan, place } = &self.steps[join_at];
            let r::Scan::Join(join) = scan else {
                return false;
            };
            if join.join_type != r::JoinType::Inner {
                return false;
            }
            let sides = [&*join.left, &*join.right].map(|side| {
                let mut ids = side.column_list().iter().map(|column| column.id);
                self.origins(*place, &mut ids)
            });
            let filters = iter::successors(Some(join_at), |&at| {
                self.steps[at].place.parent.filter(|&parent| {
                    matches!(
                        self.steps[parent].scan,
                        r::Scan::Filter(_)
                            | r::Scan::Join(_)
                            | r::Scan::Project(_)
                            | r::Scan::WithRef(_)
                            | r::Scan::Table(_)
                    )
                })
            })
            .filter(|&at| at == join_at || matches!(self.steps[at].scan, r::Scan::Filter(_)));
            !filters
                .flat_map(|at| conjuncts[at].iter().map(move |it| (at, it)))
                .any(|(at, it)| {
                    let read = self.origins(self.steps[at].place, &mut it.columns.iter().copied());
                    sides.iter().all(|side| side.intersects(&read))
                })
        })
    }
}

/// The columns that a scan computes for each row or group of its input.
pub(super) fn computed_columns(scan: &r::Scan) -> &[r::ComputedColumn] {
    match scan {
        r::Scan::Project(project) => &project.exprs,
        r::Scan::Aggregate(aggregate) => &aggregate.base.group_by_list,
        r::Scan::Pivot(pivot) => &pivot.group_by_list,
        _ => &[],
    }
}

type Conjuncts = Vec<Vec<Predicate>>;

/// A condition as BigQuery's planner reads it.
#[derive(Clone, Default)]
pub(super) struct Predicate {
    /// Its value if that is the same for every row, with `None` for `NULL`.
    value: Option<Option<bool>>,
    columns: Vec<usize>,
}

impl Predicate {
    fn of(expression: &r::Expr, catalog: &dyn Catalog) -> Result<Self> {
        if let Some((B::InternalOr, args)) = expression.as_builtin_call() {
            let mut any = Predicate {
                value: Some(Some(false)),
                columns: Vec::new(),
            };
            for arg in args {
                let arg = Predicate::of(arg, catalog)?;
                if arg.value == Some(Some(true)) {
                    return Ok(arg);
                }
                any.value = any.value.and_then(|any| Some(any.and(arg.value?)));
                any.columns.extend(arg.columns);
            }
            return Ok(any);
        }
        if let Some((B::If, [_, value, otherwise])) = expression.as_builtin_call()
            && value.as_literal().is_some()
            && value.as_literal() == otherwise.as_literal()
        {
            return Predicate::of(value, catalog);
        }
        let nodes = Node::Expr(expression).descendants();
        let columns = nodes.filter_map(|node| match node.as_expr()? {
            r::Expr::ColumnRef { column, .. } => Some(column.id),
            _ => None,
        });
        let columns = Vec::from_iter(columns);
        let value = match expression.as_literal() {
            Some(value) => Some(value.clone()),
            None if columns.is_empty() => {
                match evaluated_constant(catalog, expression, ConstantEvaluator::Statement)? {
                    ConstantEvaluation::Evaluated(value) => Some(value),
                    _ => None,
                }
            }
            None => None,
        };
        Ok(Predicate {
            value: value.and_then(|value| match value {
                r::Value::Bool(value) => Some(Some(value)),
                r::Value::Null => Some(None),
                _ => None,
            }),
            columns,
        })
    }
}
