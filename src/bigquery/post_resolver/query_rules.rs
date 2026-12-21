//! The unpositioned rules BigQuery checks while it walks the query, reporting the first
//! violation in its order.
//!
//! BigQuery reads a node's inputs before the node itself: a scan's input before its own
//! expressions, a WITH query's entries before its body, a join's sides before its condition,
//! and a call's arguments before the call. So an inner query block's violation wins over an
//! outer one's, and among siblings the one written first wins. Each rule below is a check of
//! one node, made either before its children (SAFE and collation on a call, and INTERSECT or
//! EXCEPT ALL on a set operation) or after them (the rest). The exceptions, measured against
//! BigQuery's dry runs:
//! - an aggregate or analytic call's WHERE filter is read after the call's own checks;
//! - a multi-level aggregate's nested aggregation, then its shape, waits for the end of the
//!   scan that computes it;
//! - INTERSECT and EXCEPT DISTINCT check their column types after their first input, UNION
//!   DISTINCT after its last;
//! - a called SQL function's body is read at its first call, after the call's arguments, and
//!   is checked by every rule here but the IS_FIRST count and encryption; creating a
//!   function, like creating a view, checks none of them;
//! - multi-level rewrite rejections, the IS_FIRST count, the ST_NEAREST_NEIGHBORS arguments and
//!   aggregate-only spatial and elementwise functions are reported after the whole walk, in
//!   that order.

use super::walk::{CalledFunctions, called_body};
use super::*;
use crate::function::Function;
use crate::resolved::visit::Node;

/// Walks `stmt` for the query rules `checking` applies, reporting the first violation in
/// BigQuery's order, and returns whether an encryption call needs its arguments checked.
pub(super) fn first_query_violation(
    stmt: &r::Statement,
    checking: Checking,
    context: Context<'_>,
) -> Result<bool> {
    // A view or function body leaves every rule here to the statements that read or call it.
    if checking.defers_body() {
        return Ok(false);
    }
    let mut walk = Walk {
        rules: Rules::of(checking, context.folded_script),
        options: context.options,
        functions: CalledFunctions::new(),
        stack: Vec::with_capacity(32),
        children: Vec::new(),
        deferred: Vec::new(),
        groups: Vec::new(),
        in_a_column_default: 0,
        encryption: false,
        rewrites: multilevel::Rewrites::default(),
        is_first_count: false,
        nearest_neighbor_argument: None,
        aggregate_form: None,
    };
    walk.stack.extend([
        Step::Release(0),
        Step::Enter(Visit {
            node: Node::Statement(stmt),
            location: Location::Statement,
        }),
    ]);
    walk.run()?;
    walk.rewrites.raise()?;
    if walk.is_first_count {
        analytic::is_first_count_on_a_read_column(stmt, context.options)?;
    }
    if let Some(error) = walk.nearest_neighbor_argument {
        return Err(error);
    }
    if let Some(message) = walk.aggregate_form {
        return reject(message);
    }
    Ok(walk.encryption)
}

/// Which rule families `Checking` applies.
#[derive(Clone, Copy)]
struct Rules {
    folded_script: bool,
    /// Aggregate, analytic, composite-type and collation rules, which a table with a foreign
    /// key that does not reference a primary key never reaches.
    query: bool,
    /// Rejected builtin calls, which only queries, DML and DCL check outside a folded script.
    function_calls: bool,
}

impl Rules {
    fn of(checking: Checking, folded_script: bool) -> Rules {
        Rules {
            folded_script,
            query: checking != Checking::ForeignKeyWithoutPrimaryKey,
            function_calls: matches!(checking, Checking::Ordinary | Checking::Dml | Checking::Dcl)
                && !folded_script,
        }
    }
}

#[derive(Clone, Copy)]
enum Step<'a> {
    Enter(Visit<'a>),
    Leave(Visit<'a>),
    /// Walks the nested aggregation of each multi-level aggregate deferred since the index,
    /// then checks its shape.
    Release(usize),
    Shape(&'a r::AggregateCall),
    SetOperationColumns(&'a r::SetOperationScan),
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
}

impl<'a> Visit<'a> {
    fn child(self, node: Node<'a>) -> Visit<'a> {
        let location = match (self.location, node.as_scan()) {
            (Location::Statement, Some(r::Scan::GraphTable(_))) => Location::GraphTable,
            (location, _) => location,
        };
        Visit { node, location }
    }
}

struct Walk<'a, 'o> {
    rules: Rules,
    options: &'o crate::AnalyzeOptions,
    functions: CalledFunctions,
    stack: Vec<Step<'a>>,
    children: Vec<Node<'a>>,
    deferred: Vec<(Visit<'a>, &'a r::AggregateCall, &'a r::AggregateGrouping)>,
    groups: Vec<&'a r::AnalyticFunctionGroup>,
    in_a_column_default: usize,
    encryption: bool,
    rewrites: multilevel::Rewrites,
    is_first_count: bool,
    nearest_neighbor_argument: Option<Error>,
    aggregate_form: Option<String>,
}

impl<'a> Walk<'a, '_> {
    fn run(&mut self) -> Result<()> {
        while let Some(step) = self.stack.pop() {
            match step {
                Step::Enter(visit) => self.enter(visit)?,
                Step::Leave(visit) => self.leave(visit)?,
                Step::Release(from) => self.release(from),
                Step::Shape(call) => multilevel::shape_restriction(call).map_or(Ok(()), reject)?,
                Step::SetOperationColumns(scan) => {
                    composite_grouping::set_operation_composite_column(scan)?;
                }
            }
        }
        Ok(())
    }

    fn enter(&mut self, visit: Visit<'a>) -> Result<()> {
        match visit.node {
            Node::Expr(expr) => {
                if self.rules.function_calls && self.in_a_column_default == 0 {
                    rejected_calls::before_arguments(expr)?;
                }
                if self.rules.query {
                    aggregate::safe_call(expr)?;
                    collation::before_arguments(expr, self.rules.folded_script)?;
                }
            }
            Node::AnalyticFunctionGroup(group) => {
                if self.rules.query && visit.location != Location::GraphTable {
                    composite_grouping::partition_by_composite(group)?;
                }
                self.groups.push(group);
            }
            Node::Scan(r::Scan::SetOperation(scan)) if self.rules.query => {
                set_operation::all_quantifier(scan)?;
            }
            Node::ColumnDefaultValue(_) => self.in_a_column_default += 1,
            _ => {}
        }
        self.stack.push(Step::Leave(visit));
        if visit.node.as_scan().is_some() {
            self.stack.push(Step::Release(self.deferred.len()));
        }
        self.push_inputs(visit);
        Ok(())
    }

    /// Pushes the children BigQuery reads before `visit`'s own checks, the first on top.
    fn push_inputs(&mut self, visit: Visit<'a>) {
        let mut column_check = None;
        match visit.node {
            Node::Expr(r::Expr::AggregateFunctionCall(call)) => {
                let r::AggregateCall {
                    hint_list: _,
                    function: _,
                    written_alias: _,
                    args,
                    collation_list: _,
                    distinct: _,
                    null_handling: _,
                    where_expr: _,
                    having_modifier,
                    order_by_item_list: _,
                    limit,
                    multi_level: _,
                    ty: _,
                    error_mode: _,
                    signature: _,
                } = &**call;
                self.children.extend(args.iter().map(Node::Expr));
                self.children.extend(
                    having_modifier
                        .iter()
                        .map(|having| Node::Expr(&having.expr)),
                );
                self.children.extend(limit.as_deref().map(Node::Expr));
            }
            Node::Expr(r::Expr::AnalyticFunctionCall(call)) => {
                let r::AnalyticCall {
                    hint_list: _,
                    function: _,
                    written_alias: _,
                    args,
                    collation_list: _,
                    distinct: _,
                    null_handling: _,
                    where_expr: _,
                    window_frame,
                    ty: _,
                    error_mode: _,
                    signature: _,
                } = &**call;
                self.children.extend(args.iter().map(Node::Expr));
                if let Some(frame) = window_frame {
                    let offsets = [frame.start.offset(), frame.end.offset()];
                    self.children
                        .extend(offsets.into_iter().flatten().map(Node::Expr));
                }
            }
            node => {
                push_children_except_options(node, &mut self.children);
                if let Some(r::Scan::SetOperation(scan)) = node.as_scan()
                    && self.rules.query
                    && visit.location != Location::GraphTable
                {
                    debug_assert_eq!(self.children.len(), scan.input_item_list.len());
                    column_check = composite_grouping::inputs_before_the_column_check(scan)
                        .map(|inputs| (inputs, scan));
                }
            }
        }
        for (index, child) in self.children.drain(..).enumerate().rev() {
            if let Some((inputs, scan)) = column_check
                && index + 1 == inputs
            {
                self.stack.push(Step::SetOperationColumns(scan));
            }
            self.stack.push(Step::Enter(visit.child(child)));
        }
    }

    fn leave(&mut self, visit: Visit<'a>) -> Result<()> {
        match visit.node {
            Node::Expr(expr) => {
                self.after_arguments(visit, expr)?;
                if let Some(body) = called_body(expr, &mut self.functions) {
                    self.stack.extend(body.rev().map(|node| {
                        Step::Enter(Visit {
                            node,
                            location: Location::CalledBody,
                        })
                    }));
                }
            }
            Node::Scan(scan) => {
                if let r::Scan::Sample(sample) = scan {
                    tablesample::tablesample_shape(sample)?;
                }
                if self.rules.query {
                    self.rewrites.observe_scan(scan);
                }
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
        let rules = self.rules;
        match expr {
            r::Expr::FunctionCall {
                function: Function::Builtin(builtin),
                args,
                ..
            } => {
                if rules.function_calls {
                    // the encryption checks read only the statement's own calls
                    self.encryption |=
                        in_the_statement && encryption::checks_the_call(*builtin, args);
                    if self.in_a_column_default == 0 {
                        rejected_calls::after_arguments(expr)?;
                    }
                }
                if rules.query {
                    collation::collated_array_is_distinct(expr)?;
                }
                if rules.query && !rules.folded_script && visit.location != Location::GraphTable {
                    composite_grouping::distinct_from_composite(expr)?;
                }
            }
            r::Expr::AggregateFunctionCall(call) => {
                if rules.query {
                    aggregate::aggregate_call(call)?;
                    self.rewrites.observe_call(call);
                }
                if rules.function_calls && self.aggregate_form.is_none() {
                    self.aggregate_form = rejected_calls::aggregate_form_rejection(call);
                }
                if let Some(where_expr) = &call.where_expr {
                    self.stack
                        .push(Step::Enter(visit.child(Node::Expr(where_expr))));
                }
                if let Some(grouping) = &call.multi_level {
                    self.deferred.push((visit, call, grouping));
                }
            }
            r::Expr::AnalyticFunctionCall(call) => {
                let group = *self
                    .groups
                    .last()
                    .expect("an analytic call is computed by its function group");
                if rules.query {
                    aggregate::analytic_call(call)?;
                    analytic::distinct_modifier(call)?;
                    analytic::null_handling_modifier(call)?;
                }
                if rules.function_calls {
                    analytic::tf_idf_window(call, group)?;
                }
                if rules.query {
                    analytic::range_null_order(call, group)?;
                    // SHORTCUT: the count's liveness walk reads only the statement, so a called
                    // body's IS_FIRST count, which BigQuery rejects at the call, goes unchecked;
                    // replace with a liveness walk that follows called bodies.
                    self.is_first_count |= in_the_statement
                        && analytic::is_first_count_may_be_rejected(call, self.options);
                }
                if rules.function_calls && self.nearest_neighbor_argument.is_none() {
                    self.nearest_neighbor_argument =
                        rejected_calls::nearest_neighbor_analytic_argument_rejection(call);
                }
                if let Some(where_expr) = &call.where_expr {
                    self.stack
                        .push(Step::Enter(visit.child(Node::Expr(where_expr))));
                }
            }
            _ => {}
        }
        Ok(())
    }

    fn release(&mut self, from: usize) {
        for (visit, call, grouping) in self.deferred.drain(from..).rev() {
            if self.rules.query {
                self.stack.push(Step::Shape(call));
            }
            let r::AggregateGrouping {
                group_by_list,
                hint_list: _,
                aggregate_list,
                having_expr,
            } = grouping;
            let parts = group_by_list
                .iter()
                .chain(aggregate_list)
                .map(Node::ComputedColumn)
                .chain(having_expr.as_deref().map(Node::Expr));
            self.stack
                .extend(parts.rev().map(|part| Step::Enter(visit.child(part))));
        }
    }
}
