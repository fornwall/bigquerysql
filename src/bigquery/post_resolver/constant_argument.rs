//! The arguments that must be constant once BigQuery has simplified the query: the default of
//! LAG and LEAD, and the point and count of ST_NEAREST_NEIGHBORS.
//!
//! Simplifying replaces a column by the expression that an inner query computes it from, a scalar
//! subquery by the expression that it selects if it surely returns one row, and a conditional by
//! a branch if its condition is constant. BigQuery's error names what is left of
//! the argument, a column (`Deref`) or a call (`Function`). BigQuery reports none if it drops the
//! call, because nothing reads the result or because the query surely returns no rows. An
//! argument passes unless this module can tell that BigQuery refuses it.

use super::liveness::{Location, Reads};
use super::*;
use crate::catalog::TableKind;
use crate::function::BuiltinFunction as B;
use crate::resolved::visit::{Node, Visitable as _};
use std::collections::HashMap;

/// The arguments of `call` that must be constant and are not literals, with their positions.
pub(super) fn constant_arguments(
    call: &r::AnalyticCall,
) -> impl Iterator<Item = (usize, &r::Expr)> {
    let first = match call.function {
        Function::Builtin(B::Lag | B::Lead | B::StNearestNeighbors) => 2,
        _ => call.args.len(),
    };
    (1..)
        .zip(&call.args)
        .skip(first)
        .filter(|(_, arg)| !matches!(arg, r::Expr::Literal { .. } | r::Expr::Parameter { .. }))
}

pub(super) fn validate(stmt: &r::Statement) -> Result<()> {
    let mut query = Simplifier::default();
    let mut errors = Vec::new();
    let reads = Reads::walk(stmt, |node, ancestors| {
        query.read(node, ancestors);
        if let Some(call) = node.as_expr().and_then(r::Expr::as_analytic_call) {
            let error = constant_arguments(call).find_map(|(position, arg)| {
                let found = match query.varying(arg, inside_expression(ancestors))? {
                    Varying::Column => "Deref",
                    Varying::Call => "Function",
                };
                Some(format!(
                    "Argument {position} to analytic function '{}' has to be a constant. Found \
                     {found}.",
                    call.function.name()
                ))
            });
            errors.extend(error.map(|error| (Location::of(ancestors), error)));
        }
    });
    if query.may_drop_calls {
        return Ok(());
    }
    let liveness = reads.liveness(stmt);
    let error = errors
        .into_iter()
        .find(|(location, _)| liveness.surely_reads(location));
    reject_if(error.map(|(_, error)| error))
}

/// What is left of an expression that is surely not constant.
#[derive(Clone, Copy)]
enum Varying {
    Column,
    Call,
}

#[derive(Default)]
struct Simplifier<'a> {
    /// What is left of each computed column, `None` if it may be constant.
    computed: HashMap<usize, Option<Varying>>,
    /// The columns of each `WITH` entry, and whether it returns one row.
    with_entries: HashMap<&'a str, (&'a [r::ResolvedColumn], Option<bool>)>,
    /// Whether BigQuery may drop calls whose result is read.
    may_drop_calls: bool,
}

impl<'a> Simplifier<'a> {
    /// Reads a node after its children.
    fn read(&mut self, node: Node<'a>, ancestors: &[Node<'a>]) {
        self.may_drop_calls |= match node {
            Node::ComputedColumn(r::ComputedColumn { column, expr }) => {
                let varying = self.varying(expr, inside_expression(ancestors));
                let varying = match (varying, ancestors.last()) {
                    // Only a projection's expression replaces the column.
                    (Some(_), Some(Node::Scan(scan))) if !matches!(scan, r::Scan::Project(_)) => {
                        Some(Varying::Column)
                    }
                    (varying, _) => varying,
                };
                self.computed.insert(column.id, varying);
                false
            }
            Node::WithEntry(entry) => {
                let one_row = self.returns_one_row(&entry.subquery);
                let columns = entry.subquery.column_list();
                (self.with_entries.insert(&entry.name, (columns, one_row))).is_some()
            }
            Node::Scan(r::Scan::WithRef(with_ref)) => {
                let entry = self.with_entries.get(with_ref.with_query_name.as_str());
                let columns = entry.map_or(&[][..], |(columns, _)| columns);
                for (outer, inner) in with_ref.column_list.iter().zip(columns) {
                    if let Some(&varying) = self.computed.get(&inner.id) {
                        self.computed.insert(outer.id, varying);
                    }
                }
                false
            }
            Node::Scan(r::Scan::Join(join)) => {
                (join.join_expr.as_ref()).is_some_and(|on| self.may_reject_every_row(on))
            }
            Node::Scan(r::Scan::Array(array)) => {
                (array.join_expr.as_ref()).is_some_and(|on| self.may_reject_every_row(on))
            }
            Node::Scan(r::Scan::Filter(filter)) => self.may_reject_every_row(&filter.predicate),
            Node::Scan(r::Scan::LimitOffset(scan)) => !matches!(
                scan.limit,
                r::Expr::Literal {
                    value: r::Value::Int64(1..),
                    ..
                }
            ),
            Node::Scan(r::Scan::Table(scan)) => scan.table.kind() == Some(TableKind::View),
            Node::Scan(r::Scan::Tvf(_)) => true,
            Node::Expr(r::Expr::FunctionCall { function, args, .. }) => match function {
                Function::Builtin(function @ (B::InternalAnd | B::InternalOr)) => {
                    let ignored = Some(*function == B::InternalAnd);
                    args.iter()
                        .any(|arg| bool_literal(arg) != ignored && self.may_be_constant(arg))
                }
                Function::Builtin(B::If | B::InternalCaseNoValue) => args
                    .as_chunks::<2>()
                    .0
                    .iter()
                    .any(|[condition, _]| self.may_be_constant(condition)),
                _ => false,
            },
            _ => false,
        };
    }

    fn may_reject_every_row(&self, condition: &r::Expr) -> bool {
        bool_literal(condition) != Some(true) && self.may_be_constant(condition)
    }

    fn may_be_constant(&self, condition: &r::Expr) -> bool {
        let is_replaced_by_a_constant = |node: Node<'_>| {
            (node.as_expr()).is_some_and(|e| is_replaced_late(e) && self.varying(e, true).is_none())
        };
        self.varying(condition, true).is_none()
            || condition.descendants().any(is_replaced_by_a_constant)
    }

    /// Whether `scan` returns one row, `None` if that is not known.
    fn returns_one_row(&self, scan: &r::Scan) -> Option<bool> {
        let mut all_known = true;
        let mut inputs = vec![scan];
        while let Some(scan) = inputs.pop() {
            match scan {
                r::Scan::SingleRow => {}
                r::Scan::Aggregate(aggregate)
                    if aggregate.base.group_by_list.is_empty()
                        && aggregate.base.grouping_set_list.is_empty() => {}
                r::Scan::Project(project) => inputs.push(&project.input),
                r::Scan::Analytic(analytic) => inputs.push(&analytic.input),
                r::Scan::OrderBy(order_by) => inputs.push(&order_by.input),
                r::Scan::LimitOffset(limit) => inputs.push(&limit.input),
                r::Scan::With(with) => inputs.push(&with.query),
                r::Scan::Join(join) => {
                    all_known &= join.join_expr.is_none();
                    inputs.extend([&*join.left, &*join.right]);
                }
                r::Scan::WithRef(with_ref) => {
                    match self.with_entries.get(with_ref.with_query_name.as_str())?.1 {
                        Some(true) => {}
                        not_one_row => return not_one_row,
                    }
                }
                r::Scan::Table(_)
                | r::Scan::Array(_)
                | r::Scan::Aggregate(_)
                | r::Scan::Filter(_)
                | r::Scan::SetOperation(_) => return Some(false),
                _ => all_known = false,
            }
        }
        all_known.then_some(true)
    }

    /// What is left of `expr`, or `None` if it may be constant. `inside_expression` is whether
    /// `expr` is in a subquery or a `WITH` expression.
    fn varying(&self, expr: &r::Expr, inside_expression: bool) -> Option<Varying> {
        let varying = |expr: &r::Expr| self.varying(expr, inside_expression);
        match expr {
            r::Expr::ColumnRef { column, .. } => self.varying_column(column),
            r::Expr::AggregateFunctionCall(_)
            | r::Expr::ArrayAggregate(_)
            | r::Expr::AnalyticFunctionCall(_) => Some(Varying::Column),
            r::Expr::FunctionCall {
                function: Function::Builtin(function),
                args,
                ..
            } => self.varying_call(*function, args, inside_expression),
            r::Expr::Cast { expr, ty, .. } if expr.ty() == ty => varying(expr),
            r::Expr::Cast { expr, ty, .. } => {
                let varies =
                    !inside_expression && is_replaced_late(expr) || varying(expr).is_some();
                (varies && !matches!(ty, Type::Struct(_) | Type::Array(_))).then_some(Varying::Call)
            }
            r::Expr::MakeStruct { fields, .. } => fields.iter().find_map(varying),
            r::Expr::GetStructField { expr, .. } | r::Expr::GetJsonField { expr, .. } => {
                match &**expr {
                    r::Expr::ColumnRef { column, .. } if self.computed.contains_key(&column.id) => {
                        None
                    }
                    r::Expr::ColumnRef { .. }
                    | r::Expr::GetStructField { .. }
                    | r::Expr::GetJsonField { .. } => varying(expr),
                    _ => None,
                }
            }
            r::Expr::SubqueryExpr(subquery) => match subquery.subquery_type {
                r::SubqueryType::Scalar => {
                    let one_row = self.returns_one_row(&subquery.subquery)?;
                    match subquery.subquery.column_list() {
                        [column] if one_row => self.varying_column(column),
                        _ => Some(Varying::Column),
                    }
                }
                r::SubqueryType::Array => {
                    let has = |scan: fn(&r::Scan) -> bool| {
                        let mut nodes = subquery.subquery.descendants();
                        nodes.any(|node| matches!(node, Node::Scan(s) if scan(s)))
                    };
                    // BigQuery may replace `ARRAY(SELECT x FROM UNNEST(a) x)` by `a`.
                    (has(|scan| matches!(scan, r::Scan::Table(_)))
                        || !has(|scan| matches!(scan, r::Scan::Array(_))))
                    .then_some(Varying::Column)
                }
                r::SubqueryType::Exists => Some(Varying::Call),
                r::SubqueryType::In => Some(match subquery.in_expr.as_deref() {
                    Some(r::Expr::Literal { .. }) => Varying::Column,
                    _ => Varying::Call,
                }),
            },
            r::Expr::WithExpr(with) => self.varying(&with.expr, true),
            r::Expr::Literal { .. }
            | r::Expr::Parameter { .. }
            | r::Expr::Constant { .. }
            | r::Expr::SystemVariable { .. }
            | r::Expr::FunctionCall { .. }
            | r::Expr::CatalogColumnRef { .. }
            | r::Expr::ArgumentRef { .. }
            | r::Expr::MakeProto { .. }
            | r::Expr::GetProtoField { .. }
            | r::Expr::GraphGetElementProperty(_) => None,
        }
    }

    fn varying_column(&self, column: &r::ResolvedColumn) -> Option<Varying> {
        let computed = self.computed.get(&column.id).copied();
        computed.unwrap_or(Some(Varying::Column))
    }

    fn varying_call(
        &self,
        function: B,
        args: &[r::Expr],
        inside_expression: bool,
    ) -> Option<Varying> {
        let varies = |arg: &r::Expr| self.varying(arg, inside_expression).is_some();
        let stays = match function {
            // The branches may all be the same constant.
            B::If | B::InternalCaseNoValue => args.chunks(2).filter_map(<[_]>::last).any(varies),
            B::InternalCaseWithValue => false,
            _ if function.is_volatile() => return args.is_empty().then_some(Varying::Column),
            _ => {
                let is_computed_early = !inside_expression
                    && !matches!(
                        function,
                        B::ArrayConcat
                            | B::InternalArrayAtOffset
                            | B::InternalArrayAtOrdinal
                            | B::InternalMakeArray
                            | B::InternalSafeArrayAtOffset
                            | B::InternalSafeArrayAtOrdinal
                    );
                let varies = |arg| varies(arg) || is_computed_early && is_replaced_late(arg);
                // A NULL argument may leave a NULL.
                args.iter().any(varies) && args.iter().all(|arg| varies(arg) || is_never_null(arg))
            }
        };
        stays.then_some(Varying::Call)
    }
}

fn inside_expression(ancestors: &[Node<'_>]) -> bool {
    ancestors.iter().any(|node| matches!(node, Node::Expr(_)))
}

/// Whether BigQuery replaces `expr` only after it has computed most calls whose arguments are
/// constant, so that it keeps a call with this argument even if a constant replaces `expr`. Inside
/// a subquery or a `WITH` expression it replaces columns first.
fn is_replaced_late(expr: &r::Expr) -> bool {
    match expr {
        r::Expr::ColumnRef { .. } | r::Expr::WithExpr(_) => true,
        r::Expr::SubqueryExpr(subquery) => subquery.subquery_type == r::SubqueryType::Scalar,
        _ => false,
    }
}

fn bool_literal(expr: &r::Expr) -> Option<bool> {
    match expr {
        r::Expr::Literal {
            value: r::Value::Bool(value),
            ..
        } => Some(*value),
        _ => None,
    }
}

/// Whether `expr` is a constant that is surely not NULL.
fn is_never_null(expr: &r::Expr) -> bool {
    match expr {
        r::Expr::Literal { value, .. } => !matches!(value, r::Value::Null),
        r::Expr::FunctionCall {
            function: Function::Builtin(function),
            args,
            ..
        } => {
            matches!(
                function,
                B::CurrentDate
                    | B::CurrentDatetime
                    | B::CurrentTimestamp
                    | B::DateAdd
                    | B::DateSub
                    | B::DatetimeAdd
                    | B::DatetimeSub
                    | B::TimestampAdd
                    | B::TimestampSub
            ) && args.iter().all(is_never_null)
        }
        _ => false,
    }
}
