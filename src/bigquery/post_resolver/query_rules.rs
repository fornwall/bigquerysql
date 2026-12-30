//! The unpositioned rules BigQuery checks while it walks the query, reporting the first
//! violation in its order.
//!
//! BigQuery reads a node's inputs before the node itself: a scan's input before its own
//! expressions, a WITH query's entries before its body, a join's sides before its condition,
//! and a call's arguments before the call. So an inner query block's violation wins over an
//! outer one's, and among siblings the one written first wins. Each rule below is a check of
//! one node, made either before its children (SAFE and collation on a call, INTERSECT or EXCEPT
//! ALL on a set operation, the clauses of a TABLESAMPLE, the options of a differential privacy
//! query and a STRUCT made in a grouping key) or after them (the rest).
//!
//! A called SQL function's body is read at its first call, after the call's arguments, and is
//! checked by every rule here but the IS_FIRST count and encryption; creating a function, like
//! creating a view, checks none of them. Multi-level rewrite errors, then the IS_FIRST count, are
//! reported after the whole walk.

use super::walk::{CalledFunctions, called_body};
use super::*;
use crate::bigquery::privacy_option::{option_value_error, reads_privacy_policy, unset_option};
use crate::encoding::json;

/// What the walk found for checks BigQuery makes after its join predicates and samples.
#[derive(Default)]
pub(super) struct LaterChecks {
    /// Whether [`simplified`] has a call to check.
    pub(super) simplified: bool,
    /// Its errors in the bodies of the functions that the statement calls.
    pub(super) in_called_bodies: Vec<(simplified::Rule, String)>,
    /// The error of the first encryption call whose keyset is not made as it must be.
    pub(super) keyset_argument: Option<&'static str>,
    pub(super) wrapped_keyset: bool,
}

/// Walks `stmt` for the first violation in BigQuery's order.
pub(super) fn first_query_violation(
    stmt: &r::Statement,
    context: Context<'_>,
) -> Result<LaterChecks> {
    let mut walk = Walk {
        stmt,
        options: context.options,
        functions: CalledFunctions::default(),
        stack: Vec::with_capacity(32),
        children: Vec::with_capacity(8),
        groups: Vec::new(),
        rewrites: multilevel::Rewrites::default(),
        multilevel_form: None,
        is_first_count: false,
        later: LaterChecks::default(),
    };
    let location = match context.root {
        AnalysisRoot::FoldedExpression => Location::FoldedScript,
        AnalysisRoot::Statement | AnalysisRoot::Expression => Location::Statement,
    };
    walk.stack.push(Visit::new(Node::Statement(stmt), location));
    walk.run()?;
    walk.rewrites.raise()?;
    if walk.is_first_count {
        analytic::is_first_count(stmt, context.options)?;
    }
    Ok(walk.later)
}

/// Where in the walk a node is, as some rules hold only in some places.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Location {
    Statement,
    GraphTable,
    CalledBody,
    /// A script expression that folds to a constant, whose calls the script checks.
    FoldedScript,
}

impl Location {
    /// Whether the rules on what BigQuery implements hold here. A script has rules of its own.
    fn is_planned(self) -> bool {
        self != Location::FoldedScript
    }
}

#[derive(Clone, Copy)]
struct Visit<'a> {
    node: Node<'a>,
    location: Location,
    /// Whether the node is a key that rows are grouped by.
    is_grouping_key: bool,
    has_read_children: bool,
}

impl<'a> Visit<'a> {
    fn new(node: Node<'a>, location: Location) -> Visit<'a> {
        Visit {
            node,
            location,
            is_grouping_key: false,
            has_read_children: false,
        }
    }
}

struct Walk<'a, 'o> {
    stmt: &'a r::Statement,
    options: &'o crate::AnalyzeOptions,
    functions: CalledFunctions,
    stack: Vec<Visit<'a>>,
    /// The children of the node being entered; a field for its memory to be used again.
    children: Vec<Node<'a>>,
    groups: Vec<&'a r::AnalyticFunctionGroup>,
    rewrites: multilevel::Rewrites,
    /// The first form of multi-level aggregation that BigQuery lacks, among the calls of the scan
    /// being read. It says so once it has checked the modifiers of all of them.
    multilevel_form: Option<Error>,
    is_first_count: bool,
    later: LaterChecks,
}

impl<'a> Walk<'a, '_> {
    fn run(&mut self) -> Result<()> {
        while let Some(visit) = self.stack.pop() {
            if visit.has_read_children {
                self.leave(visit)?;
            } else {
                self.enter(visit)?;
            }
        }
        self.multilevel_form.take().map_or(Ok(()), Err)
    }

    fn enter(&mut self, visit: Visit<'a>) -> Result<()> {
        match visit.node {
            Node::Expr(expr) => {
                if visit.location.is_planned() {
                    unsupported_calls::safe_prefix(expr)?;
                    if let Some(r::Value::Json(text)) = expr.as_literal() {
                        reject_if(json::check_nesting(text).err())?;
                    }
                    if let r::Expr::Cast {
                        type_parameters: Some(_),
                        ..
                    } = expr
                    {
                        reject!("Parameterized types are not allowed in CAST expressions.");
                    }
                }
                if let r::Expr::AggregateFunctionCall(call) = expr
                    && let Some(grouping) = &call.multi_level
                {
                    let mut keys = grouping.group_by_list.iter();
                    keys.try_for_each(|key| composite_grouping::made_struct_key(&key.expr))?;
                }
                aggregate::safe_call(expr)?;
                let is_folded = visit.location == Location::FoldedScript;
                collation::before_arguments(expr, is_folded)?;
            }
            Node::AnalyticFunctionGroup(group) => {
                if visit.location != Location::GraphTable {
                    composite_grouping::partition_by_composite(group)?;
                }
                self.groups.push(group);
            }
            Node::Scan(r::Scan::SetOperation(scan)) => {
                all_quantifier(scan)?;
            }
            Node::Scan(r::Scan::Sample(sample)) => {
                tablesample::sample_clause(sample)?;
            }
            Node::Scan(r::Scan::PrivacyAggregate(scan))
                if scan.mode == r::PrivacyMode::DifferentialPrivacy =>
            {
                privacy_options(self.stmt, scan)?;
            }
            Node::ComputedColumn(key) if visit.is_grouping_key => {
                composite_grouping::made_struct_key(&key.expr)?;
            }
            // BigQuery applies these rules to the query that reads a property.
            Node::GraphPropertyDefinition(_) => return Ok(()),
            _ => {}
        }
        if matches!(
            visit.node,
            Node::Expr(_) | Node::Scan(_) | Node::AnalyticFunctionGroup(_)
        ) {
            self.stack.push(Visit {
                has_read_children: true,
                ..visit
            });
        }
        let creates_a_table = matches!(
            visit.node,
            Node::CreateTableStmt(_)
                | Node::CreateTableAsSelectStmt(_)
                | Node::CreateMaterializedViewStmt(_)
        );
        // No rule reads an option or hint, or another operand without inputs of its own. BigQuery
        // evaluates the default of a column and the key of a table that it creates as constants,
        // which are no part of a query.
        let is_read = |child: Node<'_>| match child {
            Node::ResolvedOption(_) | Node::ColumnDefaultValue(_) | Node::OutputColumn(_) => false,
            Node::Expr(_) if creates_a_table => false,
            Node::Expr(r::Expr::Literal { value, .. }) => matches!(value, r::Value::Json(_)),
            Node::Expr(r::Expr::ColumnRef { .. } | r::Expr::Parameter { .. }) => false,
            _ => true,
        };
        let aggregation = visit.node.as_scan().and_then(r::Scan::aggregate_base);
        let keys = aggregation.map_or(&[][..], |base| &base.group_by_list);
        visit.node.children(&mut self.children);
        let children = self.children.drain(..).rev();
        for child in children.filter(|child| is_read(*child)) {
            let is_grouping_key = matches!(child, Node::ComputedColumn(column)
                if keys.as_ptr_range().contains(&std::ptr::from_ref(column)));
            let location = match (visit.location, child) {
                (Location::Statement, Node::Scan(r::Scan::GraphTable(_))) => Location::GraphTable,
                (location, _) => location,
            };
            self.stack.push(Visit {
                is_grouping_key,
                ..Visit::new(child, location)
            });
        }
        Ok(())
    }

    fn leave(&mut self, visit: Visit<'a>) -> Result<()> {
        match visit.node {
            Node::Expr(expr) => {
                self.after_arguments(visit, expr)?;
                if let Some(body) = called_body(expr, &mut self.functions) {
                    let location = match visit.location {
                        Location::FoldedScript => Location::FoldedScript,
                        _ => Location::CalledBody,
                    };
                    (self.stack).extend(body.rev().map(|node| Visit::new(node, location)));
                }
            }
            Node::Scan(scan) => {
                match scan {
                    r::Scan::LimitOffset(scan) => {
                        self.count_is_not_null("LIMIT", Some(&scan.limit))?;
                        self.count_is_not_null("OFFSET", scan.offset.as_ref())?;
                    }
                    r::Scan::Sample(sample) => tablesample::sample_of_a_base_table(sample)?,
                    r::Scan::Pivot(pivot) => composite_grouping::pivot_by_composite(pivot)?,
                    r::Scan::SetOperation(set) if visit.location != Location::GraphTable => {
                        composite_grouping::set_operation_composite_column(set)?;
                    }
                    _ => {}
                }
                grouping_sets::aggregation_limits(scan)?;
                self.rewrites.observe_scan(scan);
                self.multilevel_form.take().map_or(Ok(()), Err)?;
            }
            Node::AnalyticFunctionGroup(_) => {
                self.groups.pop();
            }
            _ => {}
        }
        Ok(())
    }

    /// Checks the operand of a LIMIT or OFFSET, `clause`.
    fn count_is_not_null(&self, clause: &str, count: Option<&r::Expr>) -> Result<()> {
        let value = count.and_then(|count| crate::analyzer::known_value(count, self.options));
        if value == Some(&r::Value::Null) {
            reject!("{clause} value should not be NULL");
        }
        Ok(())
    }

    fn after_arguments(&mut self, visit: Visit<'a>, expr: &'a r::Expr) -> Result<()> {
        let in_the_statement = visit.location != Location::CalledBody;
        let is_folded = visit.location == Location::FoldedScript;
        if !is_folded {
            self.observe_later(expr, in_the_statement);
        }
        match expr {
            r::Expr::FunctionCall {
                function: Function::Builtin(builtin),
                args,
                ..
            } => {
                if visit.location.is_planned() {
                    unsupported_calls::unsupported_call(*builtin, args)?;
                }
                collation::collated_array_is_distinct(expr)?;
                if !is_folded && visit.location != Location::GraphTable {
                    composite_grouping::distinct_from_composite(expr)?;
                }
            }
            r::Expr::AggregateFunctionCall(call) => {
                aggregate::aggregate_call(call)?;
                self.count_is_not_null("LIMIT", call.limit.as_deref())?;
                self.rewrites.observe_call(call);
                if self.multilevel_form.is_none() {
                    self.multilevel_form = multilevel::unsupported_form(call).err();
                }
            }
            r::Expr::AnalyticFunctionCall(call) => {
                let group = *self
                    .groups
                    .last()
                    .expect("an analytic call is computed by its function group");
                aggregate::analytic_call(call)?;
                analytic::null_handling_modifier(call)?;
                if !is_folded {
                    analytic::partitioned_window(call, group)?;
                }
                analytic::range_null_order(call, group)?;
                self.is_first_count |=
                    analytic::is_first_count_is_valid(call, self.options) != Some(true);
            }
            _ => {}
        }
        Ok(())
    }

    fn observe_later(&mut self, expr: &r::Expr, in_the_statement: bool) {
        let later = &mut self.later;
        let refused = simplified::refused_call(expr);
        if !in_the_statement {
            later.simplified |= refused.is_some();
            later.in_called_bodies.extend(refused);
            return;
        }
        later.simplified |= refused.is_some()
            || (expr.as_analytic_call())
                .is_some_and(|call| simplified::constant_arguments(call).next().is_some());
        if let Some((builtin, args)) = expr.as_builtin_call() {
            later.simplified |= builtin == B::AiScore;
            later.wrapped_keyset |= encryption::wraps_a_keyset(builtin);
            later.keyset_argument =
                (later.keyset_argument).or_else(|| encryption::keyset_argument(builtin, args));
        }
    }
}

/// INTERSECT ALL or EXCEPT ALL, in a query or a graph query, which BigQuery rejects once the
/// whole statement resolves, when its query walk reaches the operation.
fn all_quantifier(scan: &r::SetOperationScan) -> Result<()> {
    let (all, distinct) = match scan.op_type {
        r::SetOperationType::IntersectAll => ("INTERSECT ALL", "INTERSECT DISTINCT"),
        r::SetOperationType::ExceptAll => ("EXCEPT ALL", "EXCEPT DISTINCT"),
        r::SetOperationType::UnionAll
        | r::SetOperationType::UnionDistinct
        | r::SetOperationType::IntersectDistinct
        | r::SetOperationType::ExceptDistinct => return Ok(()),
    };
    reject!("{all} is not supported. Only {distinct} is supported.")
}

/// Checks the options of one of the statement's differential privacy queries that BigQuery reads
/// only to run it.
fn privacy_options(stmt: &r::Statement, scan: &r::PrivacyAggregateScan) -> Result<()> {
    let options = &scan.option_list;
    reject_if(options.iter().find_map(option_value_error))?;
    let is_unset = |name: &&str| !has_option(options, name);
    match ["EPSILON", "DELTA"].into_iter().find(is_unset) {
        Some(name) if !reads_privacy_policy(&scan.input, &privacy_policy_entries(stmt)) => {
            reject!("{}", unset_option(name))
        }
        _ => Ok(()),
    }
}

fn privacy_policy_entries(stmt: &r::Statement) -> Vec<&str> {
    let mut entries = Vec::new();
    for (node, _) in nodes_through_called_bodies(Node::Statement(stmt)) {
        if let Node::WithEntry(entry) = node
            && reads_privacy_policy(&entry.subquery, &entries)
        {
            entries.push(entry.name.as_str());
        }
    }
    entries
}
