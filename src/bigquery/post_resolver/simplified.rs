//! The rules BigQuery checks once it has simplified the query: the arguments that must be constant
//! (the default of LAG and LEAD, and the point and count of ST_NEAREST_NEIGHBORS), and that a FULL
//! JOIN compares its sides for equality.
//!
//! Simplifying replaces a column by the expression that an inner query computes it from, a scalar
//! subquery by the expression that it selects if it surely returns one row, and a conditional by
//! a branch if its condition is constant. The error about an argument names what is left of it, a
//! column (`Deref`) or a call (`Function`). BigQuery reports neither error if it drops the call or
//! the join, because nothing reads the result or because the query surely returns no rows. A query
//! passes unless this module can tell that BigQuery refuses it.

use super::liveness::{Location, Reads};
use super::*;
use crate::analyzer::{ColumnIdSet, referenced_column_ids};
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
    let mut arguments = Vec::new();
    let mut joins = Vec::new();
    let reads = Reads::walk(stmt, |node, ancestors| {
        query.read(node, ancestors);
        match node {
            Node::Expr(r::Expr::AnalyticFunctionCall(call)) => {
                let error = constant_arguments(call).find_map(|(position, arg)| {
                    let found = match query.simplify(arg, inside_expression(ancestors)) {
                        Simplified::Column => "Deref",
                        Simplified::Call => "Function",
                        _ => return None,
                    };
                    Some(format!(
                        "Argument {position} to analytic function '{}' has to be a constant. \
                         Found {found}.",
                        call.function.name()
                    ))
                });
                arguments.extend(error.map(|error| (Location::of(ancestors), error)));
            }
            Node::Scan(r::Scan::Join(join)) if query.lacks_an_equality(join, ancestors) => {
                let error = "FULL OUTER JOIN cannot be used without a condition that is an \
                             equality of fields from both sides of the join.";
                joins.push((Location::of(ancestors), error.to_owned()));
            }
            _ => {}
        }
    });
    // BigQuery filters the rows of `SELECT 1 UNION ALL SELECT 2`, and may leave constants.
    if query.may_drop_rows || query.narrows && query.unites_constant_rows {
        return Ok(());
    }
    // A reader may filter a WITH entry's rows.
    joins.retain(|(location, _)| !(query.narrows && location.is_in_a_with_entry()));
    let liveness = reads.liveness(stmt);
    let error = arguments
        .into_iter()
        .chain(joins)
        .find(|(location, _)| liveness.surely_reads(location));
    reject_if(error.map(|(_, error)| error))
}

/// What simplifying leaves of an expression.
#[derive(Clone, Copy)]
enum Simplified<'a> {
    Constant(&'a r::Value),
    Column,
    Call,
    /// A constant that is not NULL, such as the current date.
    NotNull,
    /// Possibly a constant.
    Unknown,
}

impl Simplified<'_> {
    /// What is left of `self = other`.
    fn equal(self, other: Self) -> Self {
        use r::Value as V;
        match (self, other) {
            (Simplified::Constant(V::Null), _) => self,
            (_, Simplified::Constant(V::Null)) => other,
            (
                Simplified::Constant(left @ (V::Bool(_) | V::Int64(_) | V::String(_))),
                Simplified::Constant(right @ (V::Bool(_) | V::Int64(_) | V::String(_))),
            ) => Simplified::bool(left == right),
            (Simplified::Unknown, _) | (_, Simplified::Unknown) => Simplified::Unknown,
            _ if self.varies() || other.varies() => Simplified::Call,
            _ => Simplified::Unknown,
        }
    }

    fn bool(value: bool) -> Self {
        static BOOLS: [r::Value; 2] = [r::Value::Bool(false), r::Value::Bool(true)];
        Simplified::Constant(&BOOLS[usize::from(value)])
    }

    fn as_bool(self) -> Option<bool> {
        match self {
            Simplified::Constant(r::Value::Bool(value)) => Some(*value),
            _ => None,
        }
    }

    fn varies(self) -> bool {
        matches!(self, Simplified::Column | Simplified::Call)
    }
}

#[derive(Default)]
struct Simplifier<'a> {
    computed: HashMap<usize, Simplified<'a>>,
    /// The columns of each `WITH` entry, and whether it returns one row.
    with_entries: HashMap<&'a str, (&'a [r::ResolvedColumn], Option<bool>)>,
    /// Whether BigQuery may drop calls whose result is read, or a whole input.
    may_drop_rows: bool,
    /// Whether a condition filters rows somewhere in the statement.
    narrows: bool,
    unites_constant_rows: bool,
}

impl<'a> Simplifier<'a> {
    /// Reads a node after its children.
    fn read(&mut self, node: Node<'a>, ancestors: &[Node<'a>]) {
        self.narrows |= self.may_reject_nulls(node);
        self.may_drop_rows |= match node {
            Node::ComputedColumn(r::ComputedColumn { column, expr }) => {
                let mut simplified = self.simplify(expr, inside_expression(ancestors));
                // Only a projection's expression replaces the column.
                if simplified.varies()
                    && matches!(ancestors.last(), Some(Node::Scan(scan)) if !matches!(scan, r::Scan::Project(_)))
                {
                    simplified = Simplified::Column;
                }
                self.computed.insert(column.id, simplified);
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
                    if let Some(&simplified) = self.computed.get(&inner.id) {
                        self.computed.insert(outer.id, simplified);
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
            Node::SetOperationItem(item) => {
                self.unites_constant_rows |= self.returns_one_row(&item.scan) == Some(true);
                false
            }
            // A branch or an operand that BigQuery drops may hold a query. One in an analytic
            // call's argument does not hold the call.
            Node::Expr(r::Expr::FunctionCall {
                function: Function::Builtin(function),
                args,
                ..
            }) if !(ancestors.iter())
                .any(|node| matches!(node, Node::Expr(r::Expr::AnalyticFunctionCall(_)))) =>
            {
                let may_be = |condition, unlike| {
                    let condition = self.simplify(condition, true);
                    !condition.varies() && condition.as_bool() != unlike
                };
                match function {
                    B::InternalAnd => args.iter().any(|arg| may_be(arg, Some(true))),
                    B::InternalOr => args.iter().any(|arg| may_be(arg, Some(false))),
                    B::If | B::InternalCaseNoValue => {
                        let (branches, _) = args.as_chunks::<2>();
                        branches
                            .iter()
                            .any(|[condition, _]| !self.simplify(condition, true).varies())
                    }
                    _ => false,
                }
            }
            _ => false,
        };
    }

    fn may_reject_every_row(&self, condition: &r::Expr) -> bool {
        let condition = self.simplify(condition, true);
        !condition.varies() && condition.as_bool() != Some(true)
    }

    /// Whether `node` may leave out rows whose columns are NULL, which turns an outer join below it
    /// into an inner join.
    fn may_reject_nulls(&self, node: Node<'_>) -> bool {
        let condition = match node {
            Node::Scan(r::Scan::Filter(filter)) => Some(&filter.predicate),
            Node::Scan(r::Scan::Join(join)) if join.join_type == r::JoinType::Inner => {
                join.join_expr.as_ref()
            }
            Node::Scan(r::Scan::Array(array)) => array.join_expr.as_ref(),
            _ => None,
        };
        condition.is_some_and(|condition| self.simplify(condition, true).as_bool() != Some(true))
    }

    /// Whether `join` surely stays a FULL JOIN without an equality to join on.
    fn lacks_an_equality(&self, join: &r::JoinScan, ancestors: &[Node<'_>]) -> bool {
        let mut query_block = (ancestors.iter().rev()).take_while(|node| node.as_expr().is_none());
        join.join_type == r::JoinType::Full
            && (join.join_expr.as_ref()).is_some_and(|on| self.never_matches_rows_by_key(on, join))
            && !query_block.any(|&node| self.may_reject_nulls(node))
            // `x IN (subquery)` filters the rows of a FULL JOIN whose input is filtered.
            && !(self.narrows && ancestors.iter().any(|&node| is_an_in_subquery(node)))
    }

    fn never_matches_rows_by_key(&self, condition: &r::Expr, join: &r::JoinScan) -> bool {
        let lacks_key = |condition| self.never_matches_rows_by_key(condition, join);
        let simplify = |expr| self.simplify(expr, true);
        if !simplify(condition).varies() {
            return false;
        }
        let r::Expr::FunctionCall {
            function: Function::Builtin(function),
            args,
            ..
        } = condition
        else {
            return match condition {
                r::Expr::ColumnRef { column, .. } => !self.computed.contains_key(&column.id),
                r::Expr::SubqueryExpr(_) | r::Expr::WithExpr(_) => false,
                _ => true,
            };
        };
        match function {
            B::InternalAnd => (args.iter())
                .all(|conjunct| simplify(conjunct).as_bool() == Some(true) || lacks_key(conjunct)),
            B::InternalOr => {
                let mut disjuncts =
                    (args.iter()).filter(|arg| self.simplify(arg, true).as_bool() != Some(false));
                let first = disjuncts.next();
                disjuncts.any(|disjunct| Some(disjunct) != first) || first.is_some_and(lacks_key)
            }
            B::InternalNot => !matches!(
                args[0],
                r::Expr::FunctionCall {
                    function: Function::Builtin(B::InternalNot),
                    ..
                }
            ),
            B::InternalEqual => {
                let is_true = |arg| simplify(arg).as_bool() == Some(true);
                let sides = |arg| self.varying_sides(arg, join);
                match (sides(&args[0]), sides(&args[1])) {
                    _ if is_true(&args[0]) => lacks_key(&args[1]),
                    _ if is_true(&args[1]) => lacks_key(&args[0]),
                    _ if matches!(args[0].ty(), Type::Struct(_)) => false,
                    ([true, true], _) | (_, [true, true]) => true,
                    (left, right) => left == right && left != [false; 2],
                }
            }
            B::If | B::InternalCaseNoValue => simplify(&args[0]).varies(),
            B::InternalCaseWithValue => false,
            _ => true,
        }
    }

    /// Whether the value of `expr` depends on the left and on the right side of `join`.
    fn varying_sides(&self, expr: &r::Expr, join: &r::JoinScan) -> [bool; 2] {
        let mut read = ColumnIdSet::default();
        referenced_column_ids(expr.as_node(), &mut read);
        [join.left.column_list(), join.right.column_list()].map(|side| {
            side.iter()
                .any(|column| read.contains(&column.id) && self.column(column).varies())
        })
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

    /// What is left of `expr`. `inside_expression` is whether `expr` is in a subquery or a `WITH`
    /// expression, or BigQuery reads it after replacing its columns.
    fn simplify<'e>(&self, expr: &'e r::Expr, inside_expression: bool) -> Simplified<'e>
    where
        'a: 'e,
    {
        let simplify = |expr| self.simplify(expr, inside_expression);
        match expr {
            r::Expr::Literal { value, .. } => Simplified::Constant(value),
            r::Expr::ColumnRef { column, .. } => self.column(column),
            r::Expr::AggregateFunctionCall(_)
            | r::Expr::ArrayAggregate(_)
            | r::Expr::AnalyticFunctionCall(_) => Simplified::Column,
            r::Expr::FunctionCall {
                function: Function::Builtin(function),
                args,
                ..
            } => self.call(*function, args, inside_expression),
            r::Expr::Cast { expr, ty, .. } if expr.ty() == ty => simplify(expr),
            r::Expr::Cast { expr, ty, .. } => {
                let varies =
                    !inside_expression && is_replaced_late(expr) || simplify(expr).varies();
                if varies && !matches!(ty, Type::Struct(_) | Type::Array(_)) {
                    Simplified::Call
                } else {
                    Simplified::Unknown
                }
            }
            r::Expr::MakeStruct { fields, .. } => {
                let mut fields = fields.iter().map(simplify);
                (fields.find(|field| field.varies())).unwrap_or(Simplified::Unknown)
            }
            r::Expr::GetStructField { expr, .. } | r::Expr::GetJsonField { expr, .. } => {
                match &**expr {
                    r::Expr::ColumnRef { column, .. } if self.computed.contains_key(&column.id) => {
                        Simplified::Unknown
                    }
                    r::Expr::ColumnRef { .. }
                    | r::Expr::GetStructField { .. }
                    | r::Expr::GetJsonField { .. } => simplify(expr),
                    _ => Simplified::Unknown,
                }
            }
            r::Expr::SubqueryExpr(subquery) => match subquery.subquery_type {
                r::SubqueryType::Scalar => match self.returns_one_row(&subquery.subquery) {
                    None => Simplified::Unknown,
                    Some(one_row) => match subquery.subquery.column_list() {
                        [column] if one_row => self.column(column),
                        _ => Simplified::Column,
                    },
                },
                r::SubqueryType::Array => {
                    let has = |scan: fn(&r::Scan) -> bool| {
                        let mut nodes = subquery.subquery.descendants();
                        nodes.any(|node| matches!(node, Node::Scan(s) if scan(s)))
                    };
                    // BigQuery may replace `ARRAY(SELECT x FROM UNNEST(a) x)` by `a`.
                    if has(|scan| matches!(scan, r::Scan::Table(_)))
                        || !has(|scan| matches!(scan, r::Scan::Array(_)))
                    {
                        Simplified::Column
                    } else {
                        Simplified::Unknown
                    }
                }
                r::SubqueryType::Exists => Simplified::Call,
                r::SubqueryType::In => match subquery.in_expr.as_deref() {
                    Some(r::Expr::Literal { .. }) => Simplified::Column,
                    _ => Simplified::Call,
                },
            },
            r::Expr::WithExpr(with) => self.simplify(&with.expr, true),
            r::Expr::Parameter { .. }
            | r::Expr::Constant { .. }
            | r::Expr::SystemVariable { .. }
            | r::Expr::FunctionCall { .. }
            | r::Expr::CatalogColumnRef { .. }
            | r::Expr::ArgumentRef { .. }
            | r::Expr::GraphGetElementProperty(_) => Simplified::Unknown,
        }
    }

    fn column(&self, column: &r::ResolvedColumn) -> Simplified<'a> {
        let computed = self.computed.get(&column.id).copied();
        computed.unwrap_or(Simplified::Column)
    }

    fn call<'e>(&self, function: B, args: &'e [r::Expr], inside_expression: bool) -> Simplified<'e>
    where
        'a: 'e,
    {
        let simplify = |arg| self.simplify(arg, inside_expression);
        // Whether a constant replaces the argument only after BigQuery has computed the call.
        let stays = |arg| !inside_expression && is_replaced_late(arg);
        match function {
            B::InternalAnd | B::InternalOr => {
                let neutral = function == B::InternalAnd;
                let mut left = Simplified::bool(neutral);
                for arg in args {
                    let right = match simplify(arg) {
                        value if value.as_bool() == Some(!neutral) => return value,
                        _ if stays(arg) => Simplified::Call,
                        value => value,
                    };
                    left = match (left, right) {
                        _ if left.as_bool().is_some() => right,
                        _ if right.as_bool().is_some() => left,
                        _ if left.varies() && right.varies() => Simplified::Call,
                        _ => Simplified::Unknown,
                    };
                }
                left
            }
            B::InternalEqual if !args.iter().any(stays) => {
                simplify(&args[0]).equal(simplify(&args[1]))
            }
            B::If | B::InternalCaseNoValue | B::InternalCaseWithValue => {
                let has_base = function == B::InternalCaseWithValue;
                let (base, args) = args.split_at(usize::from(has_base));
                let (branches, otherwise) = args.as_chunks::<2>();
                // BigQuery replaces the columns of a branch that it chooses late.
                let has_a_late_part = |expr: &r::Expr| {
                    let mut nodes = expr.descendants();
                    nodes.any(|node| node.as_expr().is_some_and(is_replaced_late))
                };
                let mut is_late = inside_expression || base.iter().any(has_a_late_part);
                let base = base.first().map(|base| self.simplify(base, true));
                for [condition, value] in branches {
                    is_late |= has_a_late_part(condition);
                    let condition = self.simplify(condition, true);
                    match base.map_or(condition, |base| base.equal(condition)) {
                        Simplified::Constant(r::Value::Bool(true)) => {
                            return self.simplify(value, is_late);
                        }
                        Simplified::Constant(_) => {}
                        condition if !condition.varies() => return Simplified::Unknown,
                        // Two branches that are the same constant replace IF, and not CASE.
                        _ if function == B::If => {
                            let otherwise = self.simplify(&otherwise[0], true);
                            return match (self.simplify(value, true), otherwise) {
                                (Simplified::Constant(a), Simplified::Constant(b)) if a == b => {
                                    otherwise
                                }
                                (Simplified::Constant(_), Simplified::Constant(_)) => {
                                    Simplified::Call
                                }
                                (a, b) if a.varies() || b.varies() => Simplified::Call,
                                _ => Simplified::Unknown,
                            };
                        }
                        _ => return Simplified::Call,
                    }
                }
                (otherwise.first()).map_or(Simplified::Unknown, |arg| self.simplify(arg, is_late))
            }
            _ if function.is_volatile() => {
                if args.is_empty() {
                    Simplified::Column
                } else {
                    Simplified::Unknown
                }
            }
            _ => {
                let is_computed_late = matches!(
                    function,
                    B::ArrayConcat
                        | B::InternalArrayAtOffset
                        | B::InternalArrayAtOrdinal
                        | B::InternalMakeArray
                        | B::InternalSafeArrayAtOffset
                        | B::InternalSafeArrayAtOrdinal
                );
                let ignores_null = matches!(function, B::Coalesce | B::Ifnull | B::Nullif);
                let mut varies = false;
                for arg in args {
                    match simplify(arg) {
                        value if value.varies() || !is_computed_late && stays(arg) => varies = true,
                        // A NULL argument may leave a NULL.
                        Simplified::Constant(r::Value::Null) | Simplified::Unknown
                            if !ignores_null =>
                        {
                            return Simplified::Unknown;
                        }
                        _ => {}
                    }
                }
                match function {
                    _ if varies => Simplified::Call,
                    B::CurrentDate
                    | B::CurrentDatetime
                    | B::CurrentTimestamp
                    | B::DateAdd
                    | B::DateSub
                    | B::DatetimeAdd
                    | B::DatetimeSub
                    | B::TimestampAdd
                    | B::TimestampSub => Simplified::NotNull,
                    _ => Simplified::Unknown,
                }
            }
        }
    }
}

fn is_an_in_subquery(node: Node<'_>) -> bool {
    matches!(node, Node::Expr(r::Expr::SubqueryExpr(subquery))
        if subquery.subquery_type == r::SubqueryType::In)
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
