//! The rules BigQuery checks once it has simplified the query: the values of some arguments of the
//! AI and search functions, the arguments that must be constant (the default of LAG and LEAD, and
//! the point and count of ST_NEAREST_NEIGHBORS), that a FULL JOIN compares its sides for equality,
//! also the one that a MERGE is, the aggregate calls that BigQuery does not support, and the calls
//! that do not take a value of a graph.
//!
//! Simplifying replaces a column by the expression that an inner query computes it from, a scalar
//! subquery by the expression that it selects if it surely returns one row, and a conditional by
//! a branch if its condition is constant. The error about an argument names what is left of it, a
//! column (`Deref`) or a call (`Function`). BigQuery reports none of the errors if it drops the call or
//! the join, because nothing reads the result or because the query surely returns no rows. A query
//! passes unless this module can tell that BigQuery refuses it.

use super::embedding_column::argument_named;
use super::join_predicate::{Sides, join_condition};
use super::liveness::{Liveness, Location, RowCounts};
use super::walk::entry_read;
use super::*;
use crate::analyzer::functions::ai::is_object_ref;
use crate::analyzer::functions::format::has_text;
use crate::analyzer::{ColumnIdSet, referenced_column_ids};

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

/// The models that BigQuery embeds with itself. AI.SIMILARITY takes only the first.
const EMBEDDING_MODELS: [&str; 2] = ["embeddinggemma-300m", "embeddinggemma-2"];

/// The rules in the order in which BigQuery checks them.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Rule {
    EmbeddingModel,
    Endpoint,
    ErrorRatio,
    Prompt,
    Categories,
    ConstantArgument,
    FullJoin,
    Aggregate,
    GraphPath,
    GraphElement,
}

/// Why BigQuery refuses a call, whatever simplifying leaves of its arguments: a value that an AI
/// function does not take, an aggregate function that BigQuery supports only as a scalar or
/// analytic one, or only without DISTINCT, or a value of a graph.
pub(super) fn refused_call(expr: &r::Expr) -> Option<(Rule, String)> {
    let (function, signature, args) = match expr {
        r::Expr::AggregateFunctionCall(call) => {
            let Function::Builtin(function) = call.function else {
                return None;
            };
            let error = match function {
                B::ApproxTopSum if call.distinct => format!(
                    "DISTINCT aggregator 'approx_top_sum' with {} arguments is not supported.",
                    call.args.len()
                ),
                B::ElementwiseAvg
                | B::ElementwiseSum
                | B::PercentileCont
                | B::PercentileDisc
                | B::StNearestNeighbors => {
                    format!("{} aggregate function is not supported.", function.name())
                }
                _ => return None,
            };
            return Some((Rule::Aggregate, error));
        }
        r::Expr::FunctionCall {
            function:
                Function::Builtin(
                    function @ (B::AiClassify
                    | B::AiEmbed
                    | B::AiGenerate
                    | B::AiGenerateBool
                    | B::AiGenerateDouble
                    | B::AiGenerateInt
                    | B::AiIf
                    | B::AiScore
                    | B::AiSimilarity),
                ),
            signature,
            args,
            ..
        } => (function, signature, args),
        r::Expr::FunctionCall {
            function:
                Function::Builtin(
                    function @ (B::ToJson
                    | B::ToJsonString
                    | B::InternalEqual
                    | B::InternalNotEqual
                    | B::InternalIn
                    | B::InternalInArray
                    | B::Nullif
                    | B::InternalCaseWithValue),
                ),
            args,
            ..
        } => return read_graph_value(*function, args[0].ty()),
        r::Expr::SubqueryExpr(subquery) => {
            return read_graph_value(B::InternalEqual, subquery.in_expr.as_ref()?.ty());
        }
        _ => return None,
    };
    let literal = |name| argument_named(signature, args, name)?.as_literal();
    if let Some(r::Value::String(model)) = literal("model") {
        let is_embed = *function == B::AiEmbed;
        let models = &EMBEDDING_MODELS[..if is_embed { 2 } else { 1 }];
        if !models.iter().any(|known| model.eq_ignore_case(known)) {
            let name = function.name();
            let error = if is_embed && model.is_empty() {
                format!("The model argument of {name} cannot be empty.")
            } else {
                format!("Model {model} is not supported for {}.", name.to_upper())
            };
            return Some((Rule::EmbeddingModel, error));
        }
    }
    if let Some(r::Value::String(endpoint)) = literal("endpoint")
        && let Some(error) = unsupported_endpoint(*function, endpoint)
    {
        return Some((Rule::Endpoint, error));
    }
    if let Some(r::Value::Float64(ratio)) = literal("max_error_ratio")
        && !(0.0..=1.0).contains(ratio)
    {
        let name = function.name();
        let error = format!("The max_error_ratio argument to {name} must be between 0.0 and 1.0.");
        return Some((Rule::ErrorRatio, error));
    }
    if *function == B::AiScore
        && let Type::Struct(fields) = args[0].ty()
        && (fields.iter()).any(|field| field.ty.array_element() == Some(&Type::String))
    {
        let error = "Input prompt of ai.score only supports string, or struct consists of either \
                     string or object ref.";
        return Some((Rule::Prompt, error.to_owned()));
    }
    let Some(r::Value::Array(categories)) = literal("categories") else {
        return None;
    };
    let error = if !(2..=100).contains(&categories.len()) {
        "categories must be an array containing at least 2 and at most 100 elements."
    } else if categories.contains(&r::Value::Null) {
        "The category list contains a null element."
    } else {
        return None;
    };
    Some((Rule::Categories, error.to_owned()))
}

/// Why the AI function `function` does not call the model that `endpoint` names, if that is so.
/// It is not known which other embedding models BigQuery calls, so none is refused.
fn unsupported_endpoint(function: B, endpoint: &str) -> Option<String> {
    if !endpoint.starts_with("gemini-") {
        let may_be_supported = endpoint.contains('/') || endpoint.contains("embedding");
        return (!may_be_supported)
            .then(|| format!("Unsupported remote model endpoint {endpoint}."));
    }
    let supported = match (function, endpoint.starts_with("gemini-embedding")) {
        (B::AiSimilarity, _) | (B::AiEmbed, true) => return None,
        (B::AiEmbed, false) => "Vertex embedding",
        (_, true) => "Gemini",
        (_, false) => return None,
    };
    Some(format!(
        "The endpoint {endpoint} is not supported in {}. Only {supported} models are supported \
         currently.",
        function.name()
    ))
}

/// Why `function`, which makes JSON of a value of the type `ty` or compares it, does not take one.
fn read_graph_value(function: BuiltinFunction, ty: &Type) -> Option<(Rule, String)> {
    let value = ty.find_graph_value()?;
    let (rule, input) = match (ty, value) {
        (Type::GraphPath(_), _) if function != B::ToJsonString => return None,
        (Type::GraphPath(_), _) => (Rule::GraphPath, "graph path input"),
        (_, Type::GraphPath(_)) if function != B::InternalInArray => {
            (Rule::GraphPath, "nested graph path types")
        }
        _ if ty.nests_fields() => {
            let error = composite_grouping::NESTED_GRAPH_ELEMENT.to_owned();
            return Some((Rule::GraphElement, error));
        }
        _ if function != B::ToJsonString => return None,
        _ => (Rule::GraphElement, "graph element input"),
    };
    let name = function.name();
    Some((
        rule,
        format!("Function {name} with {input} is not supported yet."),
    ))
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

/// Checks these rules in `stmt`, which calls functions with the errors `in_called_bodies`.
pub(super) fn validate(stmt: &r::Statement, in_called_bodies: Vec<(Rule, String)>) -> Result<()> {
    let mut query = Simplifier::default();
    let mut findings = Vec::new();
    let liveness = Liveness::of(stmt, &mut |node, ancestors| {
        query.read(node, ancestors);
        let refused = match node {
            Node::Expr(r::Expr::AnalyticFunctionCall(call)) => {
                constant_arguments(call).find_map(|(position, arg)| {
                    let found = match query.simplify(arg, inside_expression(ancestors)) {
                        Simplified::Column => "Deref",
                        Simplified::Call(_) => "Function",
                        _ => return None,
                    };
                    let error = format!(
                        "Argument {position} to analytic function '{}' has to be a constant. \
                         Found {found}.",
                        call.function.name()
                    );
                    Some((Rule::ConstantArgument, error))
                })
            }
            Node::Expr(expr) => refused_call(expr).or_else(|| {
                let prompt = match expr.as_builtin_call() {
                    Some((B::AiScore, args)) => &args[0],
                    _ => return None,
                };
                Some((Rule::Prompt, query.refused_prompt(prompt)?))
            }),
            _ if is_a_full_join(node) && query.lacks_an_equality(node, ancestors) => {
                let error = "FULL OUTER JOIN cannot be used without a condition that is an \
                             equality of fields from both sides of the join.";
                Some((Rule::FullJoin, error.to_owned()))
            }
            _ => None,
        };
        if let Some((rule, error)) = refused {
            let mut enclosing = ancestors.iter().filter_map(|node| node.as_expr());
            let scan = ancestors.iter().rev().find_map(|node| node.as_scan());
            let aggregation = scan.and_then(r::Scan::aggregate_base);
            // The arguments of an aggregate call are not computed without rows, but the call is.
            let always_returns = rule == Rule::Aggregate
                && aggregation.is_some_and(|base| base.group_by_list.is_empty());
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
    for (rule, error) in in_called_bodies {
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
    findings.retain(|finding| {
        // BigQuery filters the rows of `SELECT 1 UNION ALL SELECT 2`, and may leave constants. A
        // reader may filter a WITH entry's rows.
        let filters_constants = query.narrows && query.unites_constant_rows;
        let may_drop_rows = query.row_drops > finding.drops_before;
        let may_be_without_rows = match finding.rule {
            Rule::EmbeddingModel
            | Rule::Endpoint
            | Rule::ErrorRatio
            | Rule::GraphPath
            | Rule::GraphElement => false,
            Rule::Prompt | Rule::Categories | Rule::Aggregate => may_drop_rows,
            Rule::ConstantArgument => may_drop_rows || filters_constants,
            Rule::FullJoin => {
                let is_in_an_entry = finding.location.is_in_a_with_entry();
                may_drop_rows || filters_constants || query.narrows && is_in_an_entry
            }
        };
        !finding.is_replaced && !may_be_without_rows && liveness.reads(&finding.location)
    });
    let first = findings.into_iter().min_by_key(|finding| finding.rule);
    reject_if(first.map(|finding| finding.error))
}

/// What simplifying leaves of an expression.
#[derive(Clone, Copy)]
enum Simplified<'a> {
    Constant(&'a r::Value),
    Column,
    Call(&'a r::Expr),
    /// A constant that is not NULL, such as the current date.
    NotNull,
    /// Possibly a constant.
    Unknown,
}

impl<'a> Simplified<'a> {
    /// What is left of `self = other`, which `expr` compares.
    fn equal(self, other: Self, expr: &'a r::Expr) -> Self {
        use r::Value as V;
        match (self, other) {
            (Simplified::Constant(V::Null), _) => self,
            (_, Simplified::Constant(V::Null)) => other,
            (Simplified::Constant(left), Simplified::Constant(right)) => {
                Simplified::bool(left == right)
            }
            (Simplified::Unknown, _) | (_, Simplified::Unknown) => Simplified::Unknown,
            _ if self.varies() || other.varies() => Simplified::Call(expr),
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
        matches!(self, Simplified::Column | Simplified::Call(_))
    }
}

/// Whether `node` is a FULL JOIN, or a `MERGE` that acts on the rows that only its target has and
/// on those that only its source has, whatever the conditions of its clauses.
pub(super) fn is_a_full_join(node: Node<'_>) -> bool {
    use crate::ast::MergeMatchType::{NotMatchedBySource, NotMatchedByTarget};
    match node {
        Node::Scan(r::Scan::Join(join)) => join.join_type == r::JoinType::Full,
        Node::MergeStmt(merge) => [NotMatchedBySource, NotMatchedByTarget]
            .iter()
            .all(|type_| (merge.when_clause_list.iter()).any(|clause| clause.match_type == *type_)),
        _ => false,
    }
}

#[derive(Default)]
struct Simplifier<'a> {
    /// What is left of the expression of each computed column, by the id of the column.
    computed: Vec<Option<Simplified<'a>>>,
    with_entries: Vec<&'a r::WithEntry>,
    row_counts: RowCounts<'a>,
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
                let mut simplified = self.simplify(expr, true);
                // Only a projection's expression replaces the column.
                if simplified.varies()
                    && matches!(ancestors.last(), Some(Node::Scan(scan)) if !matches!(scan, r::Scan::Project(_)))
                {
                    simplified = Simplified::Column;
                }
                self.set_computed(column, simplified);
                false
            }
            Node::WithEntry(entry) => {
                self.row_counts.read(entry);
                self.with_entries.push(entry);
                false
            }
            Node::Scan(r::Scan::WithRef(with_ref)) => {
                let query = entry_read(with_ref, &self.with_entries);
                let columns = query.map_or(&[][..], r::Scan::column_list);
                for (outer, inner) in with_ref.column_list.iter().zip(columns) {
                    if let Some(simplified) = self.computed(inner) {
                        self.set_computed(outer, simplified);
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
            Node::Scan(r::Scan::Table(scan)) => scan.table.kind.is_view(),
            Node::Scan(r::Scan::Tvf(scan)) => {
                matches!(scan.tvf, r::TableValuedFunctionIdentity::Catalog(_))
            }
            Node::SetOperationItem(item) => {
                self.unites_constant_rows |= self.row_counts.may_be_one(&item.scan);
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

    /// Why AI.SCORE does not take `prompt`, if that is so. It looks for a constant text that says what
    /// to do with the rest: a field of a STRUCT, or an argument of a call that joins strings.
    fn refused_prompt(&self, prompt: &r::Expr) -> Option<String> {
        let varies = |part: &r::Expr| self.simplify(part, true).varies();
        let lacks_an_instruction = match (prompt.ty(), prompt) {
            (Type::Struct(fields), _)
                if is_object_ref(prompt.ty())
                    || fields.iter().all(|field| field.ty != Type::String) =>
            {
                true
            }
            (_, r::Expr::MakeStruct { fields, .. }) => (fields.iter())
                .filter(|field| *field.ty() == Type::String)
                .all(varies),
            // The text may be in a field of a computed one.
            (Type::Struct(_), r::Expr::ColumnRef { column, .. }) => self.computed(column).is_none(),
            (Type::Struct(_), _) => false,
            _ => match self.simplify(prompt, true) {
                Simplified::Column => true,
                Simplified::Call(call) => {
                    let (name, is_safe) = match call {
                        r::Expr::FunctionCall {
                            function: Function::Builtin(function),
                            error_mode,
                            ..
                        } => (function.name(), *error_mode == r::ErrorMode::SafeErrorMode),
                        r::Expr::Cast {
                            return_null_on_error,
                            ..
                        } => ("$cast_to_STRING", *return_null_on_error),
                        _ => return None,
                    };
                    match call.as_builtin_call().filter(|_| !is_safe) {
                        Some((B::Concat | B::InternalConcatOp, args)) => args.iter().all(varies),
                        Some((B::Format, args)) => match self.simplify(&args[0], true) {
                            Simplified::Constant(r::Value::String(pattern)) => !has_text(pattern),
                            pattern if pattern.varies() => {
                                let error = "The format string argument of FORMAT in AI operator \
                                             prompts must be a non-null constant string expression.";
                                return Some(error.to_owned());
                            }
                            _ => false,
                        },
                        _ => {
                            let prefix = if is_safe { "$safefn_" } else { "" };
                            return Some(format!(
                                "Input prompt of ai.score, if provided as a string, does not \
                                 support {prefix}{name}. Also consider providing the prompt as a \
                                 struct instead."
                            ));
                        }
                    }
                }
                _ => false,
            },
        };
        lacks_an_instruction.then(|| {
            "Input prompt of ai.score must contain at least one string-literal instruction field."
                .to_owned()
        })
    }

    /// Whether `node` surely stays the FULL JOIN that it is, without an equality to join on.
    fn lacks_an_equality(&self, node: Node<'_>, ancestors: &[Node<'_>]) -> bool {
        let mut query_block = (ancestors.iter().rev()).take_while(|node| node.as_expr().is_none());
        join_condition(node).is_some_and(|(on, sides)| self.never_matches_rows_by_key(on, false, sides))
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
            r::Expr::ColumnRef { column, .. } => return self.computed(column).is_none(),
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
            B::InternalCaseWithValue => {
                (simplify(&args[0]).equal(simplify(&args[1]), condition)).varies()
            }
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

    /// What is left of `expr`. `inside_expression` is whether BigQuery reads `expr` after replacing its
    /// columns, as it does in a subquery, a `WITH` expression and what an inner query computes.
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
            } => self.call(expr, *function, args, inside_expression),
            r::Expr::Cast { expr: from, .. }
                if !inside_expression && is_replaced_late(from) || simplify(from).varies() =>
            {
                Simplified::Call(expr)
            }
            r::Expr::MakeStruct { fields, .. } => {
                let mut fields = fields.iter().map(simplify);
                (fields.find(|field| field.varies())).unwrap_or(Simplified::Unknown)
            }
            r::Expr::GetJsonField { expr, .. }
                if !inside_expression && is_replaced_late(expr) || simplify(expr).varies() =>
            {
                Simplified::Column
            }
            r::Expr::GetStructField { expr, .. } => match &**expr {
                r::Expr::ColumnRef { column, .. } if self.computed(column).is_some() => {
                    Simplified::Unknown
                }
                r::Expr::ColumnRef { .. }
                | r::Expr::GetStructField { .. }
                | r::Expr::GetJsonField { .. } => simplify(expr),
                _ => Simplified::Unknown,
            },
            r::Expr::SubqueryExpr(subquery) => match subquery.subquery_type {
                r::SubqueryType::Scalar => match subquery.subquery.column_list() {
                    [column] if self.row_counts.may_be_one(&subquery.subquery) => {
                        self.column(column)
                    }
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
                r::SubqueryType::Exists => Simplified::Call(expr),
                r::SubqueryType::In => match subquery.in_expr.as_deref() {
                    Some(r::Expr::Literal { .. }) => Simplified::Column,
                    _ => Simplified::Call(expr),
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
            | r::Expr::GetJsonField { .. }
            | r::Expr::GraphGetElementProperty(_) => Simplified::Unknown,
        }
    }

    fn column(&self, column: &r::ResolvedColumn) -> Simplified<'a> {
        self.computed(column).unwrap_or(Simplified::Column)
    }

    fn computed(&self, column: &r::ResolvedColumn) -> Option<Simplified<'a>> {
        *self.computed.get(column.id)?
    }

    fn set_computed(&mut self, column: &r::ResolvedColumn, simplified: Simplified<'a>) {
        if self.computed.len() <= column.id {
            self.computed.resize(column.id + 1, None);
        }
        self.computed[column.id] = Some(simplified);
    }

    /// What is left of `expr`, which calls `function` with `args`.
    fn call<'e>(
        &self,
        expr: &'e r::Expr,
        function: B,
        args: &'e [r::Expr],
        inside_expression: bool,
    ) -> Simplified<'e>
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
                        _ => Simplified::Call(expr),
                    };
                    left = match (left, right) {
                        _ if left.as_bool().is_some() => right,
                        _ if right.as_bool().is_some() => left,
                        _ if left.varies() && right.varies() => Simplified::Call(expr),
                        _ => Simplified::Unknown,
                    };
                }
                left
            }
            B::InternalEqual if !args.iter().any(stays) => {
                simplify(&args[0]).equal(simplify(&args[1]), expr)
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
                    match base.map_or(condition, |base| base.equal(condition, expr)) {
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
                                    Simplified::Call(expr)
                                }
                                (a, b) if a.varies() || b.varies() => Simplified::Call(expr),
                                _ => Simplified::Unknown,
                            };
                        }
                        _ => return Simplified::Call(expr),
                    }
                }
                (otherwise.first()).map_or(Simplified::Unknown, |arg| self.simplify(arg, is_late))
            }
            B::Typeof => Simplified::NotNull,
            B::AiClassify | B::AiIf | B::AiScore | B::Collate | B::Error => Simplified::Call(expr),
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
                    // BigQuery reads the part of a JSON value as a column of its own.
                    B::InternalSubscript
                    | B::JsonExtract
                    | B::JsonExtractScalar
                    | B::JsonQuery
                    | B::JsonValue
                        if varies && *args[0].ty() == Type::Json =>
                    {
                        Simplified::Column
                    }
                    _ if varies => Simplified::Call(expr),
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
    let (called, args) = expr.as_builtin_call()?;
    (called == function).then_some(args)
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
