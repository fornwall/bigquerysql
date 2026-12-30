mod layout;
mod plan;

use super::*;
use crate::ascii::AsciiCase as _;
use crate::bigquery::materialized_view_sources::read_resolved;
use crate::bigquery::option_setting::failed_to_evaluate;
use crate::encoding::interval::Interval;
use crate::function::{BuiltinFunction, Function, UserDefinedFunction};
use crate::resolved::visit::{Node, Visitable as _};
use crate::stable_sort;
use plan::{Plan, Step};

pub(super) fn evaluate_options(
    view: &mut r::CreateMaterializedViewStmt,
    catalog: &dyn crate::Catalog,
) -> Result<()> {
    for option in &mut view.base.option_list {
        if option.name.eq_ignore_case("kms_key_name") {
            continue;
        }
        let failed = failed_to_evaluate(&option.name, "materialized view OPTIONS");
        let value = crate::catalog::evaluated_request_option(catalog, &option.value, &failed)?;
        option.set_evaluated_value(value);
    }
    Ok(())
}

/// The rules on how often a materialized view is refreshed and how old its data may be.
pub(super) fn refresh_options(
    stmt: &r::Statement,
    catalog: &dyn crate::Catalog,
    values: &mut OptionValueChecker<'_>,
) -> Result<()> {
    let (options, is_created) = match stmt {
        S::CreateMaterializedView(view) => (&view.base.option_list, true),
        S::AlterObject(alter) if alter.object == ast::AlterObject::MaterializedView => {
            let path = Vec::from_iter(alter.name_path.iter().map(String::as_str));
            match &*alter.alter_action_list {
                [r::AlterAction::SetOptions { option_list }]
                    if catalog.find_table(&path).is_ok() =>
                {
                    (option_list, false)
                }
                _ => return Ok(()),
            }
        }
        _ => return Ok(()),
    };
    let mut value = |name| match named_option(options, name) {
        Some(option) => values.value(option, &OptionTarget::MaterializedView.into()),
        None => Ok(Some(Cow::Owned(r::Value::Null))),
    };
    let refreshes =
        !is_created || value("enable_refresh")?.as_deref() != Some(&r::Value::Bool(false));
    if let Some(r::Value::Float64(minutes)) = value("refresh_interval_minutes")?.as_deref()
        && refreshes
    {
        let interval = (minutes * 60_000.0) as i64;
        if !(60_000..=604_800_000).contains(&interval) {
            reject!(
                "Materialized view refresh interval in milliseconds ({interval}) must be between \
                 60000 and 604800000"
            );
        }
    }
    match value("max_staleness")?.as_deref() {
        Some(r::Value::Interval(staleness)) if *staleness != Interval::default() => {
            let days = i128::from(staleness.months() * 30 + staleness.days());
            let nanos = days * 86_400_000_000_000 + staleness.nanos();
            if !(1_800_000_000_000..=259_200_000_000_000).contains(&nanos) {
                reject!(
                    "Materialized view max_staleness in milliseconds ({staleness}) must be between \
                     1800000 and 259200000"
                );
            }
        }
        Some(_) if allows_non_incremental(options)? => {
            reject!("The max_staleness must be set for non-incremental materialized views.")
        }
        _ => {}
    }
    Ok(())
}

/// The rules on the query of a materialized view. BigQuery refreshes a view incrementally, from the
/// changes to its tables, unless the view allows that it does not.
pub(super) fn query(
    view: &r::CreateMaterializedViewStmt,
    catalog: &dyn crate::Catalog,
    values: &mut OptionValueChecker<'_>,
) -> Result<()> {
    let Some(query) = &view.base.query else {
        return Ok(());
    };
    let non_incremental = allows_non_incremental(&view.base.option_list)?;
    if non_incremental && ordered_output(query) {
        reject!(
            "Materialized views do not support ordered output and may not have a top-level ORDER \
             BY clause. Common alternatives are clustering or filtering on ROW_NUMBER()."
        );
    }
    let sources = read_resolved(query, catalog)?;
    if sources.reads_a_snapshot {
        reject!(
            "Materialized views can only reference native tables or BigLake external tables with \
             cached metadata enabled or Iceberg external tables."
        );
    }
    if let Some(name) = &sources.table_function {
        if !sources.reads_a_base_table {
            reject!("{NO_BASE_TABLE}");
        }
        reject!("Materialized view may not reference TVFs. Referenced '{name}'.");
    }
    let plan = Plan::of(query, &sources, catalog)?;
    let tables = plan.base_tables(catalog, &sources);
    let reads_a_subquery = |expr: &&r::Expr| {
        matches!(expr, r::Expr::SubqueryExpr(subquery)
            if matches!(subquery.subquery_type, r::SubqueryType::Array | r::SubqueryType::In))
    };
    if tables.is_empty() && !plan.exprs.iter().any(reads_a_subquery) {
        reject!("{NO_BASE_TABLE}");
    }
    if non_incremental {
        if plan.has(|scan| matches!(scan, r::Scan::Sample(_))) {
            reject!("{TABLESAMPLE_OPERATOR}");
        }
        return first_refusal(&mut plan.exprs.iter().filter_map(|expr| match expr {
            r::Expr::FunctionCall {
                function: Function::Builtin(function),
                ..
            } => refused_in_any_view(*function, false),
            _ => None,
        }));
    }
    let aggregates = plan.has(|scan| {
        use r::Scan::{Aggregate, Pivot, SetOperation};
        matches!(scan, Aggregate(_) | Pivot(_) | SetOperation(_))
    }) || (plan.exprs.iter()).any(|expr| matches!(expr, r::Expr::SubqueryExpr(_)));
    let exprs = (plan.exprs.iter()).filter_map(|expr| unsupported_expression(expr, aggregates));
    let scans = plan.steps.iter().filter_map(unsupported_scan);
    first_refusal(&mut exprs.chain(scans).chain(repeated_table(tables)))?;
    let conjuncts = plan.conjuncts(catalog)?;
    if !plan.reads_a_table(&conjuncts) {
        reject!("{NO_BASE_TABLE}");
    }
    if plan.has_an_unfiltered_cross_join(&conjuncts) {
        reject!("{UNSUPPORTED_JOIN_KIND}");
    }
    layout::validate(view, &plan, values)?;
    plan.hidden_grouping_key(&view.base.output_column_list)
}

/// Why BigQuery does not refresh a view incrementally, after the place of the rule in its order.
type Refusal = (u8, Cow<'static, str>);

fn first_refusal(refusals: &mut dyn Iterator<Item = Refusal>) -> Result<()> {
    let first = refusals.min_by_key(|(place, _)| *place);
    reject_if(first.map(|(_, message)| message))
}

/// Refuses a table that is read twice, the first that BigQuery meets again as it reads the scans
/// level by level (dry runs of 2026-12-22).
fn repeated_table(mut tables: Vec<(usize, String)>) -> Option<Refusal> {
    stable_sort::sort_by_key(&mut tables, |(level, _)| *level);
    let is_repeated = |at: usize| tables[..at].iter().any(|(_, name)| *name == tables[at].1);
    let (_, name) = &tables[(0..tables.len()).find(|at| is_repeated(*at))?];
    let message = format!(
        "Incremental materialized view queries may not reference the same table more than once. \
         Table {name} was seen multiple times."
    );
    Some((16, message.into()))
}

fn unsupported_scan(step: &Step<'_>) -> Option<Refusal> {
    let operation = if step.place.in_subquery { 10 } else { 6 };
    let (place, message) = match step.scan {
        r::Scan::Sample(_) => (5, TABLESAMPLE_OPERATOR),
        r::Scan::OrderBy(_) => (
            operation,
            "Incremental materialized views do not support the Sort operation.",
        ),
        r::Scan::LimitOffset(_) => (operation, LIMIT_OPERATION),
        r::Scan::Analytic(_) => (operation, ANALYTIC_OR_OFFSET_OPERATION),
        r::Scan::Array(array) if array.array_offset_column.is_some() => {
            (operation, ANALYTIC_OR_OFFSET_OPERATION)
        }
        r::Scan::SingleRow => (9, SUBQUERY_OR_UDF),
        r::Scan::Join(join) => match join.join_type {
            r::JoinType::Right | r::JoinType::Full => (11, UNSUPPORTED_JOIN_KIND),
            r::JoinType::Inner | r::JoinType::Left => return None,
        },
        r::Scan::SetOperation(set) => match set.op_type {
            r::SetOperationType::UnionAll => return None,
            r::SetOperationType::UnionDistinct => (19, UNSUPPORTED_FEATURE),
            _ => (11, UNSUPPORTED_JOIN_KIND),
        },
        r::Scan::Aggregate(aggregate) => {
            let grouping = unsupported_grouping(&aggregate.base);
            return grouping.into_iter().chain(step.unsupported_reader()).min();
        }
        r::Scan::Pivot(_) => return step.unsupported_reader(),
        r::Scan::MatchRecognize(_) => (7, TRANSFORMED_AGGREGATE_OUTPUT),
        _ => return None,
    };
    Some((place, message.into()))
}

fn unsupported_grouping(base: &r::AggregateBase) -> Option<Refusal> {
    if !base.grouping_set_list.is_empty() {
        return Some(if base.grouping_call_list.is_empty() {
            (
                14,
                "GROUPING SETS, ROLLUP, and CUBE are not supported in incremental materialized \
                 views"
                    .into(),
            )
        } else {
            (
                3,
                "Unsupported aggregation function in Incremental materialized view: GROUPING."
                    .into(),
            )
        });
    }
    base.group_by_list.iter().find_map(|key| {
        let kind = match key.column.ty {
            Type::Array(_) => "ARRAY",
            Type::Struct(_) if matches!(key.expr, r::Expr::MakeStruct { .. }) => {
                return Some((15, STRUCT_OPERATION.into()));
            }
            Type::Struct(_) => "STRUCT",
            _ => return None,
        };
        let message = format!(
            "Group by expression of type {kind} is not supported in incremental materialized views"
        );
        Some((15, message.into()))
    })
}

/// Refuses a function that BigQuery refuses in the views that it does not refresh incrementally too.
fn refused_in_any_view(function: BuiltinFunction, aggregates: bool) -> Option<Refusal> {
    use BuiltinFunction as B;
    let first_of_functions = if aggregates { 0 } else { 12 };
    let (place, message) = match function {
        B::AiClassify
        | B::AiEmbed
        | B::AiGenerate
        | B::AiGenerateBool
        | B::AiGenerateDouble
        | B::AiGenerateInt
        | B::AiIf
        | B::AiScore
        | B::AiSimilarity => {
            let name = function.name();
            let message = format!("Materialized views using the {name} function is not supported.");
            return Some((first_of_functions, message.into()));
        }
        B::SessionUser => (
            first_of_functions,
            "Materialized views may not use the SESSION_USER function.",
        ),
        B::CurrentDate | B::CurrentDatetime | B::CurrentTime | B::CurrentTimestamp => (
            21,
            "Materialized view query cannot use functions that depend on current time (example: \
             CURRENT_TIMESTAMP, CURRENT_DATE).",
        ),
        _ => return None,
    };
    Some((place, message.into()))
}

/// `aggregates` is whether the query may compute something of several rows, for which BigQuery
/// checks the functions first.
fn unsupported_expression(expr: &r::Expr, aggregates: bool) -> Option<Refusal> {
    use BuiltinFunction as B;
    let (place, message) = match expr {
        r::Expr::SubqueryExpr(subquery) => match subquery.subquery_type {
            r::SubqueryType::Array => (
                4,
                "Incremental materialized views may not use the ARRAY function.",
            ),
            r::SubqueryType::In => (
                4,
                "Incremental materialized view query contains an unsupported feature: possibly \
                 contains a subquery or references multiple tables. Please check if the query \
                 follows the allowed query pattern in the documentation.",
            ),
            _ if (subquery.subquery.descendants())
                .any(|node| matches!(node, Node::Scan(r::Scan::Table(_)))) =>
            {
                (
                    8,
                    "Incremental materialized view query contains an unsupported feature (possibly \
                     a subquery). Please check if the query follows the allowed query pattern in \
                     the documentation.",
                )
            }
            r::SubqueryType::Exists => (8, LIMIT_OPERATION),
            r::SubqueryType::Scalar => (9, SUBQUERY_OR_UDF),
        },
        r::Expr::FunctionCall {
            function: Function::Builtin(function),
            args,
            ..
        } => match function {
            B::Rand | B::GenerateUuid | B::AiTranslate | B::ObjFetchMetadata => {
                (if aggregates { 1 } else { 13 }, NON_DETERMINISTIC_FUNCTION)
            }
            B::ToJsonString if args.first().is_some_and(|arg| holds_a_struct(arg.ty())) => (
                if aggregates { 0 } else { 12 },
                "Materialized views may not use the TO_JSON_STRING function with a STRUCT input.",
            ),
            _ => return refused_in_any_view(*function, aggregates),
        },
        r::Expr::AggregateFunctionCall(call) => return unsupported_aggregation(call),
        _ => return None,
    };
    Some((place, message.into()))
}

fn holds_a_struct(ty: &Type) -> bool {
    match ty {
        Type::Array(element) => matches!(**element, Type::Struct(_)),
        ty => matches!(ty, Type::Struct(_)),
    }
}

const NON_DETERMINISTIC_FUNCTION: &str =
    "Non-deterministic functions are not supported in incremental materialized views.";
const UNSUPPORTED_FEATURE: &str =
    "Incremental materialized view query contains unsupported feature.";
const UNSUPPORTED_JOIN_KIND: &str = "The Incremental materialized view query contains an unsupported kind of join. Only inner \
     joins and left joins are allowed.";
const NO_BASE_TABLE: &str = "Materialized view query must reference at least one base table.";
const STRUCT_OPERATION: &str =
    "Incremental materialized views do not support the Struct operation.";
const TABLESAMPLE_OPERATOR: &str = "Materialized view query cannot use TABLESAMPLE operator.";
const TRANSFORMED_AGGREGATE_OUTPUT: &str = "BigQuery does not support incremental materialized views with this query shape. Incremental \
     materialized views with aggregation (an aggregate function or GROUP BY clause) must output \
     the result of the aggregation directly, without further transformation (including but not \
     limited to scalar transformations, filters, joins, and unions).";
const ANALYTIC_OR_OFFSET_OPERATION: &str =
    "Incremental materialized views do not support analytic functions or WITH OFFSET.";
const LIMIT_OPERATION: &str = "Incremental materialized views do not support the Limit operation.";
const SUBQUERY_OR_UDF: &str = "The query contains an feature that is not supported in incremental \
     materialized views (possibly a subquery or UDF).";

/// The column that `expr` returns as it is, also through casts and SQL functions that change nothing.
fn copied_column(mut expr: &r::Expr) -> Option<&r::ResolvedColumn> {
    let mut bindings = Vec::new();
    let mut scope = None;
    loop {
        match expr {
            r::Expr::ColumnRef { column, .. } => return Some(column),
            r::Expr::ArgumentRef { name, .. } => {
                let (function, args, parent): (&dyn UserDefinedFunction, &[r::Expr], _) =
                    *bindings.get(scope?)?;
                let signature = function.signature();
                let mut parameters = signature.arguments.iter();
                let index = parameters.position(|parameter| parameter.name.eq_ignore_case(name))?;
                expr = args.get(index)?;
                scope = parent;
            }
            r::Expr::FunctionCall {
                function: Function::UserDefined(function),
                args,
                ..
            } => {
                let body = function.resolved_body()?;
                bindings.push((&**function, args.as_slice(), scope));
                scope = Some(bindings.len() - 1);
                expr = body.expr;
            }
            r::Expr::Cast {
                expr: input,
                ty,
                format: None,
                ..
            } if input.ty() == ty && input.value_collation() == expr.value_collation() => {
                expr = input;
            }
            _ => return None,
        }
    }
}

fn unsupported_aggregation(call: &r::AggregateCall) -> Option<Refusal> {
    use BuiltinFunction as B;
    let name = || call.function.called_name(call.alias).to_lower();
    if matches!(call.function, Function::Builtin(B::AiAgg)) {
        return Some((1, NON_DETERMINISTIC_FUNCTION.into()));
    }
    if call.distinct {
        let message = format!(
            "Incremental materialized views do not support the DISTINCT clause for aggregation \
             function '{}'.",
            name()
        );
        return Some((2, message.into()));
    }
    let function = match &call.function {
        Function::Builtin(function) => *function,
        Function::UserDefined(function) => {
            let is_transformed = copied_column(function.resolved_body()?.expr).is_none();
            return is_transformed.then(|| (7, TRANSFORMED_AGGREGATE_OUTPUT.into()));
        }
    };
    match function {
        B::ArrayConcatAgg
        | B::ApproxQuantiles
        | B::ApproxTopCount
        | B::ApproxTopSum
        | B::StringAgg
        | B::StddevPop
        | B::StddevSamp
        | B::VarPop
        | B::VarSamp
        | B::CovarPop
        | B::CovarSamp
        | B::Corr
        | B::HllCountMerge
        | B::HllCountMergePartial
        | B::KllQuantilesInitFloat64
        | B::KllQuantilesInitInt64
        | B::KllQuantilesMergeFloat64
        | B::KllQuantilesMergeInt64
        | B::KllQuantilesMergePartial
        | B::KllQuantilesMergePointFloat64
        | B::KllQuantilesMergePointInt64 => {
            let name = name();
            let message = format!(
                "Unsupported aggregation function in Incremental materialized view: {name}."
            );
            Some((2, message.into()))
        }
        _ if call.multi_level.is_some() => Some((19, UNSUPPORTED_FEATURE.into())),
        B::ArrayAgg if holds_a_struct(&call.ty) && call.order_by_item_list.is_empty() => {
            Some((20, STRUCT_OPERATION.into()))
        }
        _ => holds_a_struct(&call.ty).then(|| (2, UNSUPPORTED_FEATURE.into())),
    }
}

fn allows_non_incremental(options: &[r::ResolvedOption]) -> Result<bool> {
    let Some(option) = named_option(options, "allow_non_incremental_definition") else {
        return Ok(false);
    };
    match option.value.as_literal() {
        Some(r::Value::Bool(value)) => Ok(*value),
        Some(r::Value::Null) => Ok(false),
        _ => Err(Error::unsupported(
            "a materialized view whose allow_non_incremental_definition value cannot be folded",
        )),
    }
}

fn ordered_output(mut query: &r::Scan) -> bool {
    loop {
        query = match query {
            r::Scan::OrderBy(_) => return true,
            r::Scan::Project(project) => &project.input,
            r::Scan::LimitOffset(limit) => &limit.input,
            r::Scan::With(with) => &with.query,
            _ => return false,
        };
    }
}
