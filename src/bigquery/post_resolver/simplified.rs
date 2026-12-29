//! The rules BigQuery checks once it has simplified the query: the values of some arguments of the
//! AI functions, the arguments that must be constant (the default of LAG and LEAD, and the point
//! and count of ST_NEAREST_NEIGHBORS), that a FULL JOIN compares its sides for equality, also the
//! one that a MERGE is, and the aggregate calls that BigQuery does not support.
//!
//! Simplifying replaces a column by the expression that an inner query computes it from, a scalar
//! subquery by the expression that it selects if it surely returns one row, and a conditional by
//! a branch if its condition is constant. The error about an argument names what is left of it, a
//! column (`Deref`) or a call (`Function`). BigQuery reports none of the errors if it drops the call or
//! the join, because nothing reads the result or because the query surely returns no rows. A query
//! passes unless this module can tell that BigQuery refuses it.

use super::liveness::{Liveness, Location};
use super::query_rules::LaterChecks;
use super::unsupported_calls::{refused_ai_argument, unsupported_aggregate_form};
use super::*;
use crate::analyzer::{ColumnIdSet, referenced_column_ids};
use crate::catalog::TableKind;
use crate::function::BuiltinFunction as B;
use crate::hash::HashMap;
use crate::resolved::visit::{Node, Visitable as _};
use crate::stable_sort;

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

/// The rules in the order in which BigQuery checks them.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Rule {
    ErrorRatio,
    Categories,
    ConstantArgument,
    FullJoin,
    Aggregate,
}

struct Finding<'a> {
    rule: Rule,
    location: Location<'a>,
    /// Whether a constant replaces an expression around it.
    is_replaced: bool,
    /// What drops rows only before an aggregation that returns a row even without them.
    drops_before: usize,
    error: String,
}

/// Checks these rules in `stmt`, where `later` has the first error about an AI function and about
/// an aggregate function, which may be in the body of a function that `stmt` calls.
pub(super) fn validate(stmt: &r::Statement, later: &LaterChecks) -> Result<()> {
    let mut query = Simplifier::default();
    let mut findings = Vec::new();
    let liveness = Liveness::of(stmt, |node, ancestors| {
        query.read(node, ancestors);
        let (rule, error) = match node {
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
                (Rule::ConstantArgument, error)
            }
            Node::Expr(r::Expr::AggregateFunctionCall(call)) => {
                (Rule::Aggregate, unsupported_aggregate_form(call))
            }
            Node::Expr(expr) => match refused_ai_argument(expr) {
                Some((rule, error)) => (rule, Some(error)),
                None => return,
            },
            Node::Scan(r::Scan::Join(_)) | Node::MergeStmt(_)
                if query.lacks_an_equality(node, ancestors) =>
            {
                let error = "FULL OUTER JOIN cannot be used without a condition that is an \
                             equality of fields from both sides of the join.";
                (Rule::FullJoin, Some(error.to_owned()))
            }
            _ => return,
        };
        if let Some(error) = error {
            let mut enclosing = ancestors.iter().filter_map(|node| node.as_expr());
            let scan = ancestors.iter().rev().find_map(|node| node.as_scan());
            let aggregation = scan.and_then(r::Scan::aggregate_base);
            let always_returns = aggregation.is_some_and(|base| base.group_by_list.is_empty());
            findings.push(Finding {
                rule,
                location: Location::of(ancestors),
                is_replaced: enclosing.any(|expr| query.replaces(expr)),
                drops_before: if always_returns { query.row_drops } else { 0 },
                error,
            });
        }
    });
    if query.may_drop_operands {
        return Ok(());
    }
    let aggregate = later.unsupported_aggregate.as_ref();
    let first = aggregate.map(|error| (Rule::Aggregate, error.clone()));
    for (rule, error) in later.refused_ai_argument.iter().cloned().chain(first) {
        if findings.iter().all(|finding| finding.rule != rule) {
            findings.push(Finding {
                rule,
                location: Location::of(&[]),
                is_replaced: false,
                drops_before: 0,
                error,
            });
        }
    }
    stable_sort::sort_by_key(&mut findings, |finding| finding.rule);
    let refused = findings.into_iter().find(|finding| {
        // BigQuery filters the rows of `SELECT 1 UNION ALL SELECT 2`, and may leave constants. A
        // reader may filter a WITH entry's rows.
        let filters_constants = query.narrows && query.unites_constant_rows;
        let may_drop_rows = query.row_drops > finding.drops_before;
        let may_be_without_rows = match finding.rule {
            Rule::ErrorRatio => false,
            Rule::Categories | Rule::Aggregate => may_drop_rows,
            Rule::ConstantArgument => may_drop_rows || filters_constants,
            Rule::FullJoin => {
                let is_in_an_entry = finding.location.is_in_a_with_entry();
                may_drop_rows || filters_constants || query.narrows && is_in_an_entry
            }
        };
        !finding.is_replaced && !may_be_without_rows && liveness.surely_reads(&finding.location)
    });
    reject_if(refused.map(|finding| finding.error))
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
            (Simplified::Constant(left), Simplified::Constant(right)) => {
                Simplified::bool(left == right)
            }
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

/// The columns of the two inputs of a join.
type Sides<'a> = [&'a [r::ResolvedColumn]; 2];

/// Whether `merge` acts on the rows that only its target has and on those that only its source
/// has, whatever the conditions of its clauses.
pub(super) fn is_a_full_join(merge: &r::MergeStmt) -> bool {
    use crate::ast::MergeMatchType::{NotMatchedBySource, NotMatchedByTarget};
    [NotMatchedBySource, NotMatchedByTarget]
        .iter()
        .all(|unmatched| (merge.when_clause_list.iter()).any(|when| when.match_type == *unmatched))
}

#[derive(Default)]
struct Simplifier<'a> {
    computed: HashMap<usize, Simplified<'a>>,
    /// The columns of each `WITH` entry, and whether it may return one row.
    with_entries: HashMap<&'a str, (&'a [r::ResolvedColumn], bool)>,
    /// The scans that may leave no rows, for which BigQuery may drop a whole input or the calls
    /// that compute its columns.
    row_drops: usize,
    /// Whether BigQuery may drop a branch or an operand of a call.
    may_drop_operands: bool,
    /// Whether a condition filters rows somewhere in the statement.
    narrows: bool,
    unites_constant_rows: bool,
}

impl<'a> Simplifier<'a> {
    /// Reads a node after its children.
    fn read(&mut self, node: Node<'a>, ancestors: &[Node<'a>]) {
        self.narrows |= self.may_reject_nulls(node);
        self.row_drops += usize::from(match node {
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
                let one_row = self.may_return_one_row(&entry.subquery);
                let columns = entry.subquery.column_list();
                self.with_entries.insert(&entry.name, (columns, one_row));
                false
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
                (join.join_expr.as_ref()).is_some_and(|on| self.may_differ_from(true, on))
            }
            Node::Scan(r::Scan::Array(array)) => {
                (array.join_expr.as_ref()).is_some_and(|on| self.may_differ_from(true, on))
            }
            Node::Scan(r::Scan::Filter(filter)) => self.may_differ_from(true, &filter.predicate),
            Node::Scan(r::Scan::LimitOffset(scan)) => {
                !matches!(scan.limit.as_literal(), Some(r::Value::Int64(1..)))
            }
            Node::Scan(r::Scan::Table(scan)) => scan.table.kind == TableKind::View,
            Node::Scan(r::Scan::Tvf(scan)) => {
                matches!(scan.tvf, r::TableValuedFunctionIdentity::Catalog(_))
            }
            Node::SetOperationItem(item) => {
                self.unites_constant_rows |= self.may_return_one_row(&item.scan);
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
                self.may_drop_operands |= match function {
                    B::InternalAnd => args.iter().any(|arg| self.may_differ_from(true, arg)),
                    B::InternalOr => args.iter().any(|arg| self.may_differ_from(false, arg)),
                    B::If | B::InternalCaseNoValue => {
                        let (branches, _) = args.as_chunks::<2>();
                        branches
                            .iter()
                            .any(|[condition, _]| !self.simplify(condition, true).varies())
                    }
                    _ => false,
                };
                false
            }
            _ => false,
        });
    }

    /// Whether a constant replaces `expr` with all that it holds.
    fn replaces(&self, expr: &r::Expr) -> bool {
        let simplified = self.simplify(expr, true);
        matches!(simplified, Simplified::Constant(_) | Simplified::NotNull)
    }

    /// Whether `condition` may be a constant other than `value`.
    fn may_differ_from(&self, value: bool, condition: &r::Expr) -> bool {
        let condition = self.simplify(condition, true);
        !condition.varies() && condition.as_bool() != Some(value)
    }

    /// Whether `node` may leave out rows whose columns are NULL, which turns an outer join below it
    /// into an inner join.
    fn may_reject_nulls(&self, node: Node<'_>) -> bool {
        let condition = match node {
            Node::Scan(r::Scan::Filter(filter)) => Some(&filter.predicate),
            Node::Scan(r::Scan::Join(join)) if join.join_type == r::JoinType::Inner => {
                join.join_expr.as_ref()
            }
            _ => None,
        };
        condition.is_some_and(|condition| self.simplify(condition, true).as_bool() != Some(true))
    }

    /// Whether `node`, a join or a `MERGE`, surely stays a FULL JOIN without an equality to join on.
    fn lacks_an_equality(&self, node: Node<'_>, ancestors: &[Node<'_>]) -> bool {
        let (on, sides) = match node {
            Node::Scan(r::Scan::Join(join)) if join.join_type == r::JoinType::Full => (
                join.join_expr.as_ref(),
                [join.left.column_list(), join.right.column_list()],
            ),
            Node::MergeStmt(merge) if is_a_full_join(merge) => (
                Some(&merge.merge_expr),
                [
                    &merge.table_scan.column_list[..],
                    merge.from_scan.column_list(),
                ],
            ),
            _ => return false,
        };
        let mut query_block = (ancestors.iter().rev()).take_while(|node| node.as_expr().is_none());
        on.is_some_and(|on| self.never_matches_rows_by_key(on, false, sides))
            && !query_block.any(|&node| self.may_reject_nulls(node))
            // `x IN (subquery)` filters the rows of a FULL JOIN whose input is filtered.
            && !(self.narrows && ancestors.iter().any(|&node| is_an_in_subquery(node)))
    }

    /// `negated` is whether `condition` is under an odd number of `NOT`s.
    fn never_matches_rows_by_key(
        &self,
        condition: &r::Expr,
        negated: bool,
        join: Sides<'_>,
    ) -> bool {
        let lacks_key = |condition| self.never_matches_rows_by_key(condition, negated, join);
        let simplify = |expr| self.simplify(expr, true);
        let is = |expr, value| simplify(expr).as_bool() == Some(value);
        if !simplify(condition).varies() {
            return false;
        }
        let (function, args) = match condition {
            r::Expr::FunctionCall {
                function: Function::Builtin(function),
                args,
                ..
            } => (function, args),
            r::Expr::Cast { .. } => return true,
            r::Expr::ColumnRef { column, .. } => return !self.computed.contains_key(&column.id),
            _ => return false,
        };
        match function {
            B::InternalNot => self.never_matches_rows_by_key(&args[0], !negated, join),
            // `NOT (a OR b)` is `NOT a AND NOT b`.
            B::InternalAnd | B::InternalOr if negated == (*function == B::InternalOr) => {
                (args.iter()).all(|conjunct| is(conjunct, !negated) || lacks_key(conjunct))
            }
            B::InternalAnd | B::InternalOr => {
                let mut disjuncts = (args.iter())
                    .filter(|arg| !is(arg, negated) && !tests_equal_columns_for_null(arg, args));
                let Some(first) = disjuncts.next() else {
                    return true;
                };
                let others: Vec<_> = disjuncts.filter(|disjunct| *disjunct != first).collect();
                let is_in_the_others = |conjunct| {
                    let mut others = others.iter().map(|other| arguments(other, B::InternalAnd));
                    others.all(|other| other.is_some_and(|other| other.contains(conjunct)))
                };
                // BigQuery joins on a conjunct that all disjuncts share, though not under `NOT`.
                let conjuncts = if others.is_empty() {
                    std::slice::from_ref(first)
                } else {
                    (arguments(first, B::InternalAnd).filter(|_| !negated)).unwrap_or_default()
                };
                !(conjuncts.iter()).any(|expr| is_in_the_others(expr) && !lacks_key(expr))
            }
            B::InternalEqual | B::InternalNotEqual => {
                let is_equal = *function == B::InternalEqual;
                let sides = |arg| self.varying_sides(arg, join);
                match (sides(&args[0]), sides(&args[1])) {
                    _ if is(&args[0], is_equal) => lacks_key(&args[1]),
                    _ if is(&args[1], is_equal) => lacks_key(&args[0]),
                    _ if negated || !is_equal => true,
                    ([true, true], _) | (_, [true, true]) => true,
                    (left, right) => left == right && left != [false; 2],
                }
            }
            B::InternalCaseWithValue => simplify(&args[0]).equal(simplify(&args[1])).varies(),
            _ => true,
        }
    }

    /// Whether the value of `expr` depends on the left and on the right side of `join`.
    fn varying_sides(&self, expr: &r::Expr, join: Sides<'_>) -> [bool; 2] {
        let mut read = ColumnIdSet::default();
        referenced_column_ids(expr.as_node(), &mut read);
        join.map(|side| {
            side.iter()
                .any(|column| read.contains(column.id) && self.column(column).varies())
        })
    }

    fn may_return_one_row(&self, scan: &r::Scan) -> bool {
        let mut inputs = vec![scan];
        while let Some(scan) = inputs.pop() {
            match scan {
                r::Scan::Aggregate(aggregate)
                    if aggregate.base.group_by_list.is_empty()
                        && aggregate.base.grouping_set_list.is_empty() => {}
                r::Scan::Project(project) => inputs.push(&project.input),
                r::Scan::Analytic(analytic) => inputs.push(&analytic.input),
                r::Scan::OrderBy(order_by) => inputs.push(&order_by.input),
                r::Scan::LimitOffset(limit) => inputs.push(&limit.input),
                r::Scan::With(with) => inputs.push(&with.query),
                r::Scan::Join(join) => inputs.extend([&*join.left, &*join.right]),
                r::Scan::WithRef(with_ref) => {
                    let entry = self.with_entries.get(with_ref.with_query_name.as_str());
                    if entry.is_some_and(|(_, one_row)| !one_row) {
                        return false;
                    }
                }
                r::Scan::Table(_)
                | r::Scan::Array(_)
                | r::Scan::Aggregate(_)
                | r::Scan::Filter(_)
                | r::Scan::SetOperation(_) => return false,
                _ => {}
            }
        }
        true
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
            r::Expr::Cast { expr, .. }
                if !inside_expression && is_replaced_late(expr) || simplify(expr).varies() =>
            {
                Simplified::Call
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
                r::SubqueryType::Scalar => match subquery.subquery.column_list() {
                    [column] if self.may_return_one_row(&subquery.subquery) => self.column(column),
                    _ => Simplified::Column,
                },
                r::SubqueryType::Array => {
                    let mut nodes = subquery.subquery.descendants();
                    // BigQuery may replace `ARRAY(SELECT x FROM UNNEST(a) x)` by `a`.
                    if nodes.any(|node| matches!(node, Node::Scan(r::Scan::Array(_)))) {
                        Simplified::Unknown
                    } else {
                        Simplified::Column
                    }
                }
                r::SubqueryType::Exists => Simplified::Call,
                r::SubqueryType::In => match subquery.in_expr.as_deref() {
                    Some(r::Expr::Literal { .. }) => Simplified::Column,
                    _ => Simplified::Call,
                },
            },
            r::Expr::WithExpr(with) => self.simplify(&with.expr, true),
            r::Expr::Cast { .. }
            | r::Expr::Parameter { .. }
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
                        value if value.varies() || !stays(arg) => value,
                        _ => Simplified::Call,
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
            B::Typeof => Simplified::NotNull,
            B::AiClassify | B::AiIf | B::AiScore => Simplified::Call,
            _ if function.is_volatile() => Simplified::Column,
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

/// The arguments of `expr` if it is a call of `function`.
fn arguments(expr: &r::Expr, function: B) -> Option<&[r::Expr]> {
    match expr {
        r::Expr::FunctionCall {
            function: Function::Builtin(called),
            args,
            ..
        } if *called == function => Some(args),
        _ => None,
    }
}

/// Whether `expr` is `a IS NULL AND b IS NULL` for columns that one of `disjuncts` compares, as in
/// `a = b OR (a IS NULL AND b IS NULL)`, which BigQuery reads as one equality.
fn tests_equal_columns_for_null(expr: &r::Expr, disjuncts: &[r::Expr]) -> bool {
    let column = |test| match arguments(test, B::InternalIsNull) {
        Some([column @ r::Expr::ColumnRef { .. }]) => Some(column),
        _ => None,
    };
    let Some([left, right]) = arguments(expr, B::InternalAnd) else {
        return false;
    };
    let tested = [column(left), column(right)];
    disjuncts.iter().any(|disjunct| {
        matches!(arguments(disjunct, B::InternalEqual), Some([a, b])
            if tested == [Some(a), Some(b)] || tested == [Some(b), Some(a)])
    })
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
