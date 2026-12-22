//! The arguments that must be constant once BigQuery has simplified the query: the default of
//! LAG and LEAD, and the point and count of ST_NEAREST_NEIGHBORS.
//!
//! Simplifying replaces a column by the expression that an inner query computes it from, and a
//! conditional by a branch if its condition is constant. BigQuery's error names what is left of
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
        query.read(node, ancestors.last());
        if let Some(call) = node.as_expr().and_then(r::Expr::as_analytic_call) {
            let error = constant_arguments(call).find_map(|(position, arg)| {
                let found = match query.varying(arg)? {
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
    with_entries: HashMap<&'a str, &'a [r::ResolvedColumn]>,
    /// Whether BigQuery may drop calls whose result is read.
    may_drop_calls: bool,
}

impl<'a> Simplifier<'a> {
    /// Reads a node after its children.
    fn read(&mut self, node: Node<'a>, parent: Option<&Node<'a>>) {
        self.may_drop_calls |= match node {
            Node::ComputedColumn(r::ComputedColumn { column, expr }) => {
                let varying = match (self.varying(expr), parent) {
                    // Only a projection's expression replaces the column.
                    (Some(_), Some(Node::Scan(scan))) if !matches!(scan, r::Scan::Project(_)) => {
                        Some(Varying::Column)
                    }
                    (varying, _) => varying,
                };
                self.computed.insert(column.id, varying);
                false
            }
            Node::WithEntry(entry) => self
                .with_entries
                .insert(&entry.name, entry.subquery.column_list())
                .is_some(),
            Node::Scan(r::Scan::WithRef(with_ref)) => {
                let entry = self.with_entries.get(with_ref.with_query_name.as_str());
                let columns = entry.copied().unwrap_or_default();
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
        let reads_a_constant = |node: Node<'_>| match node.as_expr() {
            Some(r::Expr::ColumnRef { column, .. }) => {
                matches!(self.computed.get(&column.id), Some(None))
            }
            _ => false,
        };
        self.varying(condition).is_none() || condition.descendants().any(reads_a_constant)
    }

    /// What is left of `expr`, or `None` if it may be constant.
    fn varying(&self, expr: &r::Expr) -> Option<Varying> {
        match expr {
            r::Expr::ColumnRef { column, .. } => self
                .computed
                .get(&column.id)
                .copied()
                .unwrap_or(Some(Varying::Column)),
            r::Expr::AggregateFunctionCall(_)
            | r::Expr::ArrayAggregate(_)
            | r::Expr::AnalyticFunctionCall(_) => Some(Varying::Column),
            r::Expr::FunctionCall {
                function: Function::Builtin(function),
                args,
                ..
            } => self.varying_call(*function, args),
            r::Expr::Cast { expr, ty, .. } if expr.ty() == ty => self.varying(expr),
            r::Expr::Cast { expr, ty, .. } => ((is_column(expr) || self.varying(expr).is_some())
                && !matches!(ty, Type::Struct(_) | Type::Array(_)))
            .then_some(Varying::Call),
            r::Expr::MakeStruct { fields, .. } => {
                fields.iter().find_map(|field| self.varying(field))
            }
            r::Expr::GetStructField { expr, .. } | r::Expr::GetJsonField { expr, .. } => {
                match &**expr {
                    r::Expr::ColumnRef { column, .. } if self.computed.contains_key(&column.id) => {
                        None
                    }
                    r::Expr::ColumnRef { .. }
                    | r::Expr::GetStructField { .. }
                    | r::Expr::GetJsonField { .. } => self.varying(expr),
                    _ => None,
                }
            }
            r::Expr::SubqueryExpr(subquery) => {
                let mut nodes = subquery.subquery.descendants();
                nodes.find(|node| matches!(node, Node::Scan(r::Scan::Table(_))))?;
                Some(match subquery.subquery_type {
                    r::SubqueryType::Scalar | r::SubqueryType::Array => Varying::Column,
                    r::SubqueryType::Exists | r::SubqueryType::In => Varying::Call,
                })
            }
            r::Expr::Literal { .. }
            | r::Expr::Parameter { .. }
            | r::Expr::Constant { .. }
            | r::Expr::SystemVariable { .. }
            | r::Expr::FunctionCall { .. }
            | r::Expr::CatalogColumnRef { .. }
            | r::Expr::ArgumentRef { .. }
            | r::Expr::WithExpr(_)
            | r::Expr::MakeProto { .. }
            | r::Expr::GetProtoField { .. }
            | r::Expr::GraphGetElementProperty(_) => None,
        }
    }

    fn varying_call(&self, function: B, args: &[r::Expr]) -> Option<Varying> {
        let varies = |arg: &r::Expr| self.varying(arg).is_some();
        let stays = match function {
            // The branches may all be the same constant.
            B::If | B::InternalCaseNoValue => args.chunks(2).filter_map(<[_]>::last).any(varies),
            B::InternalCaseWithValue => false,
            _ if function.is_volatile() => return args.is_empty().then_some(Varying::Column),
            _ => {
                let is_replaced_later = !matches!(
                    function,
                    B::ArrayConcat
                        | B::InternalArrayAtOffset
                        | B::InternalArrayAtOrdinal
                        | B::InternalMakeArray
                        | B::InternalSafeArrayAtOffset
                        | B::InternalSafeArrayAtOrdinal
                );
                let varies = |arg| varies(arg) || is_replaced_later && is_column(arg);
                // A NULL argument may leave a NULL.
                args.iter().any(varies) && args.iter().all(|arg| varies(arg) || is_never_null(arg))
            }
        };
        stays.then_some(Varying::Call)
    }
}

/// Whether `expr` is a column. BigQuery computes most calls whose arguments are constant before it
/// replaces columns, so that a column keeps the call even if a constant replaces the column.
fn is_column(expr: &r::Expr) -> bool {
    matches!(expr, r::Expr::ColumnRef { .. })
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
