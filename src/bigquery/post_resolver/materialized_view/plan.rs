//! The query of a materialized view as BigQuery reads it to refresh the view.

use super::*;
use crate::Catalog;
use crate::bigquery::materialized_view_sources::{Sources, source_name};
use crate::catalog::{MaterializedViewPredicate, evaluated_predicate};
use crate::hash::{HashMap, HashSet};
use crate::resolved::visit::Node;
use crate::stable_sort;
use std::rc::Rc;

/// A column by the view in whose query it is, 0 for the materialized view itself, and its id.
pub(super) type Column = (usize, usize);

/// A scan of the query, or of a view or `WITH` entry that it reads.
pub(super) struct Step<'a> {
    pub(super) scan: &'a r::Scan,
    pub(super) place: Place,
}

#[derive(Clone, Copy, Default)]
pub(super) struct Place {
    parent: Option<usize>,
    pub(super) view: usize,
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
    Aggregation,
}

impl Step<'_> {
    /// Why BigQuery does not support what reads the output of the aggregation.
    pub(super) fn unsupported_reader(&self) -> Option<Refusal> {
        match self.place.read_by {
            Reader::View => None,
            Reader::Relation => Some((17, TRANSFORMED_AGGREGATE_OUTPUT.into())),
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
    /// The columns that each column is a copy of.
    copies: HashMap<Column, Vec<Column>>,
}

impl<'a> Plan<'a> {
    pub(super) fn of(
        query: &'a r::Scan,
        sources: &'a Sources<'_>,
        catalog: &dyn Catalog,
    ) -> Result<Self> {
        let mut plan = Plan {
            steps: Vec::new(),
            exprs: Vec::new(),
            copies: HashMap::default(),
        };
        let mut with_entries = HashMap::default();
        // Two visits show that a body repeats its tables, and a third would find nothing else.
        let mut visits = HashMap::default();
        let mut enters = |body: usize| {
            let visits = visits.entry(body).or_insert(0);
            *visits += 1;
            *visits <= 2
        };
        let mut pending = vec![(Node::Scan(query), Place::default())];
        let mut children = Vec::new();
        while let Some((node, mut place)) = pending.pop() {
            match node {
                Node::Scan(r::Scan::With(with)) => {
                    let entries = with.entries.iter();
                    with_entries.extend(entries.map(|it| ((place.view, &*it.name), &it.subquery)));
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
                            let entry = with_entries[&(place.view, &*reference.with_query_name)];
                            let columns = reference.column_list.iter().zip(entry.column_list());
                            plan.copy(place, place, columns);
                            if enters(std::ptr::from_ref(entry) as usize) {
                                pending.push((Node::Scan(entry), place));
                            }
                        }
                        r::Scan::Table(table) => {
                            let name = source_name(catalog, &*table.table);
                            if let Some(body) = sources.views.get(&name) {
                                let r::Statement::Query(view) = body.statement() else {
                                    return Err(Error::unsupported(
                                        "a stored view body that is not a resolved query",
                                    ));
                                };
                                let inside = Place {
                                    view: Rc::as_ptr(body) as usize,
                                    ..place
                                };
                                let columns =
                                    table.column_list.iter().zip(&table.column_index_list);
                                let columns = columns.filter_map(|(copy, at)| {
                                    Some((copy, &view.output_columns.get(*at)?.column))
                                });
                                plan.copy(place, inside, columns);
                                if enters(inside.view) {
                                    pending.push((Node::Scan(&view.query), inside));
                                }
                            }
                            // BigQuery lets the time of a snapshot call what the query may not.
                            continue;
                        }
                        r::Scan::Project(project) => {
                            let mut exprs = project.exprs.iter().map(|computed| &computed.expr);
                            if exprs.any(|expr| copied_column(expr).is_none()) {
                                place.read_by = place.read_by.max(Reader::Projection);
                            } else {
                                place.level -= 1;
                            }
                        }
                        r::Scan::SetOperation(set) => {
                            for input in &set.input_item_list {
                                let columns = set.column_list.iter().zip(&input.output_column_list);
                                plan.copy(place, place, columns);
                            }
                            place.read_by = place.read_by.max(Reader::Relation);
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
                        && let Some(body) = function.resolved_body()
                        && enters(std::ptr::from_ref(body.expr) as usize)
                    {
                        pending.extend(body.nodes().rev().map(|node| (node, place)));
                    }
                }
                _ => {}
            }
            node.children(&mut children);
            // What a scan computes comes before its inputs.
            stable_sort::sort_by_key(&mut children, |child| matches!(child, Node::Scan(_)));
            pending.extend(children.drain(..).rev().map(|child| (child, place)));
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
            let columns = self.copies.entry((to.view, copy.id)).or_default();
            columns.push((from.view, column.id));
        }
    }

    pub(super) fn has(&self, is: fn(&r::Scan) -> bool) -> bool {
        self.steps.iter().any(|step| is(step.scan))
    }

    pub(super) fn is_copy(&self, column: Column) -> bool {
        self.copies.contains_key(&column)
    }

    /// The columns that are `NULL` in the rows for which a left join finds no match.
    pub(super) fn outer_joined_columns(&self) -> impl Iterator<Item = Column> {
        self.steps.iter().flat_map(|step| {
            let right = match step.scan {
                r::Scan::Join(join) if join.join_type == r::JoinType::Left => {
                    join.right.column_list()
                }
                _ => &[],
            };
            right.iter().map(|column| (step.place.view, column.id))
        })
    }

    /// Whether `column` of the materialized view holds the result of an aggregate function.
    pub(super) fn is_aggregated(&self, column: &r::ResolvedColumn) -> bool {
        let origins = self.origins(0, [column.id]);
        self.steps.iter().any(|step| {
            let is_read =
                |column: &r::ResolvedColumn| origins.contains(&(step.place.view, column.id));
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

    /// `columns` of `view` and those that they are copies of.
    pub(super) fn origins(
        &self,
        view: usize,
        columns: impl IntoIterator<Item = usize>,
    ) -> HashSet<Column> {
        let mut origins = HashSet::default();
        let mut pending: Vec<Column> = columns.into_iter().map(|id| (view, id)).collect();
        while let Some(column) = pending.pop() {
            if origins.insert(column) {
                pending.extend(self.copies.get(&column).into_iter().flatten());
            }
        }
        origins
    }

    /// The tables that the query reads, in views too, each with its level.
    pub(super) fn base_tables(
        &self,
        catalog: &dyn Catalog,
        sources: &Sources<'_>,
    ) -> Vec<(usize, String)> {
        let tables = self.steps.iter().filter_map(|step| match step.scan {
            r::Scan::Table(table) => Some((step.place.level, source_name(catalog, &*table.table))),
            _ => None,
        });
        tables
            .filter(|(_, name)| !sources.views.contains_key(name))
            .collect()
    }

    pub(super) fn hidden_grouping_key(&self, outputs: &[r::OutputColumn]) -> Result<()> {
        let outputs = self.origins(0, outputs.iter().map(|output| output.column.id));
        for Step { scan, place } in &self.steps {
            let keys = match scan {
                r::Scan::Project(_) => continue,
                _ => computed_columns(scan),
            };
            let is_hidden =
                |key: &r::ComputedColumn| !outputs.contains(&(place.view, key.column.id));
            if let Some(index) = keys.iter().position(is_hidden) {
                let (key, keys) = (index + 1, keys.len());
                reject!("Grouping key {key} of {keys} is not an output column.");
            }
        }
        Ok(())
    }

    /// The conjuncts of each filter and join condition, by its step.
    pub(super) fn conjuncts(&self, catalog: &dyn Catalog) -> Result<Conjuncts> {
        let conjuncts_of = |step: &Step<'_>| {
            let mut parts = Vec::from_iter(match step.scan {
                r::Scan::Filter(filter) => Some(&filter.predicate),
                r::Scan::Join(join) => join.join_expr.as_ref(),
                _ => None,
            });
            let mut conjuncts = Vec::new();
            while let Some(part) = parts.pop() {
                match part {
                    r::Expr::FunctionCall {
                        function: Function::Builtin(BuiltinFunction::InternalAnd),
                        args,
                        ..
                    } => parts.extend(args),
                    _ => conjuncts.push(predicate(part, catalog)?),
                }
            }
            Ok(conjuncts)
        };
        self.steps.iter().map(conjuncts_of).collect()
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
            let (join, view) = match &self.steps[join_at] {
                Step {
                    scan: r::Scan::Join(join),
                    place,
                } if join.join_type == r::JoinType::Inner => (join, place.view),
                _ => return false,
            };
            let sides = [&*join.left, &*join.right]
                .map(|side| self.origins(view, side.column_list().iter().map(|column| column.id)));
            let filters = std::iter::successors(Some(join_at), |&at| {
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
                    let read = self.origins(self.steps[at].place.view, it.columns.iter().copied());
                    sides.iter().all(|side| !side.is_disjoint(&read))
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

type Conjuncts = Vec<Vec<MaterializedViewPredicate>>;

fn predicate(expression: &r::Expr, catalog: &dyn Catalog) -> Result<MaterializedViewPredicate> {
    if let Some(value) = evaluated_predicate(catalog, expression)? {
        return Ok(value);
    }
    let value = expression.as_literal().and_then(|value| match value {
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
