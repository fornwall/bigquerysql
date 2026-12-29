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
use crate::encoding::json;
use crate::function::Function;
use crate::resolved::visit::Node;

/// What the walk found for checks BigQuery makes after its join predicates and samples.
#[derive(Default)]
pub(super) struct LaterChecks {
    /// Whether an argument that must be constant needs its check.
    pub(super) constant_argument: bool,
    /// Whether an encryption call needs its arguments checked.
    pub(super) encryption: bool,
    /// The error of the first aggregate call of a form BigQuery does not support.
    pub(super) unsupported_aggregate: Option<String>,
    /// The error of the first call of an AI function with an argument that BigQuery refuses.
    pub(super) refused_ai_argument: Option<(simplified::Rule, String)>,
}

/// Walks `stmt` for the query rules `checking` applies, reporting the first violation in
/// BigQuery's order.
pub(super) fn first_query_violation(
    stmt: &r::Statement,
    checking: Checking,
    context: Context<'_>,
) -> Result<LaterChecks> {
    // A view or function body leaves every rule here to the statements that read or call it.
    if checking.defers_body() {
        return Ok(LaterChecks::default());
    }
    let mut walk = Walk {
        stmt,
        folded_script: context.root == AnalysisRoot::FoldedExpression,
        options: context.options,
        functions: CalledFunctions::default(),
        stack: Vec::with_capacity(32),
        groups: Vec::new(),
        in_a_column_default: 0,
        rewrites: multilevel::Rewrites::default(),
        is_first_count: false,
        later: LaterChecks::default(),
    };
    walk.stack.push(Visit {
        node: Node::Statement(stmt),
        location: Location::Statement,
        is_grouping_key: false,
        has_read_children: false,
    });
    walk.run()?;
    walk.rewrites.raise()?;
    if walk.is_first_count {
        analytic::is_first_count(stmt, context.options)?;
    }
    Ok(walk.later)
}

/// Where in the walk a node is, as some rules leave a graph table or a called body alone.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Location {
    Statement,
    GraphTable,
    CalledBody,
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
    fn child(self, node: Node<'a>) -> Visit<'a> {
        let location = match (self.location, node.as_scan()) {
            (Location::Statement, Some(r::Scan::GraphTable(_))) => Location::GraphTable,
            (location, _) => location,
        };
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
    /// Whether the statement is a script expression, whose calls the script checks.
    folded_script: bool,
    options: &'o crate::AnalyzeOptions,
    functions: CalledFunctions,
    stack: Vec<Visit<'a>>,
    groups: Vec<&'a r::AnalyticFunctionGroup>,
    in_a_column_default: usize,
    rewrites: multilevel::Rewrites,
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
        Ok(())
    }

    fn enter(&mut self, visit: Visit<'a>) -> Result<()> {
        match visit.node {
            Node::Expr(expr) => {
                if !self.folded_script && self.in_a_column_default == 0 {
                    unsupported_calls::safe_prefix(expr)?;
                    if let Some(r::Value::Json(text)) = expr.as_literal() {
                        json::check_nesting(text).or_else(|message| reject!("{message}"))?;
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
                collation::before_arguments(expr, self.folded_script)?;
            }
            Node::AnalyticFunctionGroup(group) => {
                if visit.location != Location::GraphTable {
                    composite_grouping::partition_by_composite(group)?;
                }
                self.groups.push(group);
            }
            Node::Scan(r::Scan::SetOperation(scan)) => {
                set_operation::all_quantifier(scan)?;
            }
            Node::Scan(r::Scan::Sample(sample)) => {
                tablesample::sample_clause(sample)?;
            }
            Node::Scan(r::Scan::PrivacyAggregate(scan))
                if scan.mode == r::PrivacyMode::DifferentialPrivacy =>
            {
                differential_privacy::option_values(self.stmt, scan)?;
            }
            Node::ComputedColumn(key) if visit.is_grouping_key => {
                composite_grouping::made_struct_key(&key.expr)?;
            }
            Node::ColumnDefaultValue(_) => self.in_a_column_default += 1,
            // BigQuery applies these rules to the query that reads a property.
            Node::GraphPropertyDefinition(_) => return Ok(()),
            _ => {}
        }
        if matches!(
            visit.node,
            Node::Expr(_)
                | Node::Scan(_)
                | Node::AnalyticFunctionGroup(_)
                | Node::ColumnDefaultValue(_)
        ) {
            self.stack.push(Visit {
                has_read_children: true,
                ..visit
            });
        }
        // no rule reads an option or hint, or another operand without inputs of its own
        let is_read = |child: Node<'_>| match child {
            Node::ResolvedOption(_) => false,
            Node::Expr(r::Expr::Literal { value, .. }) => matches!(value, r::Value::Json(_)),
            Node::Expr(r::Expr::ColumnRef { .. } | r::Expr::Parameter { .. }) => false,
            _ => true,
        };
        let aggregation = visit.node.as_scan().and_then(r::Scan::aggregate_base);
        let keys = aggregation.map_or(&[][..], |base| &base.group_by_list);
        (visit.node).push_children(&mut self.stack, |child| {
            let is_grouping_key = matches!(child, Node::ComputedColumn(column)
                if keys.as_ptr_range().contains(&std::ptr::from_ref(column)));
            is_read(child).then(|| Visit {
                is_grouping_key,
                ..visit.child(child)
            })
        });
        Ok(())
    }

    fn leave(&mut self, visit: Visit<'a>) -> Result<()> {
        match visit.node {
            Node::Expr(expr) => {
                self.after_arguments(visit, expr)?;
                if let Some(body) = called_body(expr, &mut self.functions) {
                    self.stack.extend(body.rev().map(|node| Visit {
                        node,
                        location: Location::CalledBody,
                        is_grouping_key: false,
                        has_read_children: false,
                    }));
                }
            }
            Node::Scan(scan) => {
                match scan {
                    r::Scan::Sample(sample) => tablesample::sample_of_a_base_table(sample)?,
                    r::Scan::Pivot(pivot) => composite_grouping::pivot_by_composite(pivot)?,
                    r::Scan::SetOperation(set) if visit.location != Location::GraphTable => {
                        composite_grouping::set_operation_composite_column(set)?;
                    }
                    _ => {}
                }
                grouping_sets::aggregation_limits(scan)?;
                self.rewrites.observe_scan(scan);
            }
            Node::AnalyticFunctionGroup(_) => {
                self.groups.pop();
            }
            Node::ColumnDefaultValue(_) => self.in_a_column_default -= 1,
            _ => {}
        }
        Ok(())
    }

    fn after_arguments(&mut self, visit: Visit<'a>, expr: &'a r::Expr) -> Result<()> {
        let in_the_statement = visit.location != Location::CalledBody;
        match expr {
            r::Expr::FunctionCall {
                function: Function::Builtin(builtin),
                args,
                ..
            } => {
                if !self.folded_script {
                    // the encryption checks read only the statement's own calls
                    self.later.encryption |=
                        in_the_statement && encryption::has_checked_arguments(*builtin, args);
                    if self.in_a_column_default == 0 {
                        unsupported_calls::unsupported_call(expr)?;
                    }
                    if self.later.refused_ai_argument.is_none() {
                        self.later.refused_ai_argument =
                            unsupported_calls::refused_ai_argument(expr);
                    }
                }
                collation::collated_array_is_distinct(expr)?;
                if !self.folded_script && visit.location != Location::GraphTable {
                    composite_grouping::distinct_from_composite(expr)?;
                }
            }
            r::Expr::AggregateFunctionCall(call) => {
                aggregate::aggregate_call(call)?;
                self.rewrites.observe_call(call);
                if !self.folded_script && self.later.unsupported_aggregate.is_none() {
                    self.later.unsupported_aggregate =
                        unsupported_calls::unsupported_aggregate_form(call);
                }
                reject_if(multilevel::unsupported_form(call))?;
            }
            r::Expr::AnalyticFunctionCall(call) => {
                let group = *self
                    .groups
                    .last()
                    .expect("an analytic call is computed by its function group");
                aggregate::analytic_call(call)?;
                analytic::distinct_modifier(call)?;
                analytic::null_handling_modifier(call)?;
                if !self.folded_script {
                    analytic::tf_idf_window(call, group)?;
                }
                analytic::range_null_order(call, group)?;
                // SHORTCUT: the count's liveness walk reads only the statement, so a called
                // body's IS_FIRST count, which BigQuery rejects at the call, goes unchecked;
                // replace with a liveness walk that follows called bodies.
                self.is_first_count |= in_the_statement
                    && analytic::is_first_count_is_valid(call, self.options) != Some(true);
                if !self.folded_script && in_the_statement {
                    self.later.constant_argument |=
                        simplified::constant_arguments(call).next().is_some();
                }
            }
            _ => {}
        }
        Ok(())
    }
}
