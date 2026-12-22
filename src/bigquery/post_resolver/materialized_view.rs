mod definition;
mod normalized;

use super::*;
use crate::ascii::AsciiCase as _;
use crate::bigquery::materialized_view_sources::source_name;
use crate::catalog::TableKind;
use crate::function::{BuiltinFunction, Function, UserDefinedFunction};
use crate::resolved::visit::Node;

pub(super) fn evaluate_options(
    stmt: &mut r::Statement,
    catalog: Option<&dyn crate::Catalog>,
) -> Result<()> {
    let (r::Statement::CreateMaterializedView(view), Some(catalog)) = (stmt, catalog) else {
        return Ok(());
    };
    if let Some(query) = &view.base.query {
        crate::bigquery::materialized_view_sources::read_resolved(query, catalog)?;
    }
    for option in &mut view.base.option_list {
        if option.name.eq_ignore_case("kms_key_name") {
            continue;
        }
        let value = crate::catalog::evaluated_request_option(catalog, option)?;
        if !value.has_type(option.value.ty()) {
            return Err(Error::catalog_failure(
                None,
                "The request option evaluator returned a value with an incompatible type",
            ));
        }
        option.set_evaluated_value(value);
    }
    Ok(())
}

pub(super) fn non_incremental_definition_without_max_staleness(stmt: &r::Statement) -> Result<()> {
    let r::Statement::CreateMaterializedView(view) = stmt else {
        return Ok(());
    };
    if !allows_non_incremental(&view.base.option_list)? {
        return Ok(());
    }
    match named_option(&view.base.option_list, "max_staleness").map(|option| &option.value) {
        None => reject("The max_staleness must be set for non-incremental materialized views."),
        Some(value) if is_interval_literal(value) => Ok(()),
        Some(_) => Err(Error::unsupported(
            "a non-incremental materialized view whose max_staleness is not a written INTERVAL",
        )),
    }
}

fn is_interval_literal(value: &r::Expr) -> bool {
    let non_null_literal =
        |arg: &r::Expr| matches!(arg, r::Expr::Literal { value, .. } if *value != r::Value::Null);
    match value {
        r::Expr::Literal { value, .. } => matches!(value, r::Value::Interval(_)),
        r::Expr::FunctionCall { function, args, .. } => {
            matches!(
                function,
                Function::Builtin(BuiltinFunction::InternalInterval)
            ) && args.iter().all(non_null_literal)
        }
        _ => false,
    }
}

pub(super) fn materialized_view_operations(
    stmt: &r::Statement,
    catalog: &dyn crate::Catalog,
) -> Result<()> {
    let r::Statement::CreateMaterializedView(view) = stmt else {
        return Ok(());
    };
    let Some(query) = &view.base.query else {
        return Ok(());
    };
    let non_incremental = allows_non_incremental(&view.base.option_list)?;
    if non_incremental && ordered_output(query) {
        return reject(
            "Materialized views do not support ordered output and may not have a top-level ORDER \
             BY clause. Common alternatives are clustering or filtering on ROW_NUMBER().",
        );
    }
    let bodies = definition::StoredBodies::of(query, catalog)?;
    let definition = definition::Definition::collect(query, &bodies, catalog)?;
    if bodies.reads_a_snapshot {
        return reject(
            "Materialized views can only reference native tables or BigLake external tables with \
             cached metadata enabled or Iceberg external tables.",
        );
    }
    let subqueries = &definition.blocks[1..];
    let kinds = subqueries.iter().map(|block| block.enclosing.subquery);
    let array_or_in_subquery = kinds.rev().find_map(|kind| match kind {
        Some(r::SubqueryType::Array) => {
            Some("Incremental materialized views may not use the ARRAY function.")
        }
        Some(r::SubqueryType::In) => Some(
            "Incremental materialized view query contains an unsupported feature: possibly \
             contains a subquery or references multiple tables. Please check if the query follows \
             the allowed query pattern in the documentation.",
        ),
        _ => None,
    });
    if !definition.blocks[0].has_table && array_or_in_subquery.is_none() {
        return reject(NO_BASE_TABLE);
    }
    if let Some(name) = &bodies.table_function {
        definition.duplicate_source(catalog)?;
        return reject(format!(
            "Materialized view may not reference TVFs. Referenced '{name}'."
        ));
    }
    let reached = &definition.nodes;
    let has_scan = |is: fn(&r::Scan) -> bool| {
        let mut scans = reached.iter().filter_map(|node| node.as_scan());
        scans.any(is)
    };
    let mut expressions = reached.iter().filter_map(|node| node.as_expr());
    let structured_json = expressions.any(is_structured_json);
    let non_deterministic = calls(
        reached,
        &[BuiltinFunction::Rand, BuiltinFunction::GenerateUuid],
    );
    let has_aggregation = !definition.aggregates.is_empty()
        || !subqueries.is_empty()
        || has_scan(|scan| matches!(scan, r::Scan::SetOperation(_) | r::Scan::Pivot(_)));
    if !non_incremental && non_deterministic && has_aggregation {
        return non_deterministic_definition(reached, structured_json);
    }
    for (source, written, block) in &definition.samples {
        let sources = definition.sources.iter();
        if sources.filter(|other| *other == source).count() > 1
            || definition.blocks[*block].enclosing.is_in_membership
        {
            return tablesample::sampling_not_supported(written);
        }
    }
    let is_sampled = has_scan(|scan| matches!(scan, r::Scan::Sample(_)));
    if non_incremental {
        return reject_if(is_sampled.then_some(TABLESAMPLE_OPERATOR));
    }
    let aggregates = &definition.aggregates;
    let direct = |aggregate: &&definition::Aggregate<'_>| {
        aggregate.block == 0 && !aggregate.ancestors.indirect
    };
    if structured_json && aggregates.iter().any(|aggregate| direct(&aggregate)) {
        return reject(STRUCTURED_JSON);
    }
    for aggregate in aggregates.iter().filter(direct) {
        incremental_aggregate_columns(&aggregate.base.aggregate_list)?;
    }
    reject_if(array_or_in_subquery)?;
    if structured_json && has_aggregation {
        return reject(STRUCTURED_JSON);
    }
    for node in reached {
        match node {
            Node::Scan(r::Scan::Aggregate(aggregate)) => {
                incremental_aggregate_columns(&aggregate.base.aggregate_list)?;
            }
            Node::Expr(expr @ r::Expr::AggregateFunctionCall(call)) => {
                incremental_aggregation(expr)?;
                if let Some(grouping) = &call.multi_level {
                    incremental_aggregate_columns(&grouping.aggregate_list)?;
                }
            }
            Node::Scan(r::Scan::Pivot(pivot)) => {
                for expr in &pivot.pivot_expr_list {
                    incremental_aggregation(&expr.expr)?;
                }
            }
            _ => {}
        }
    }
    let has_grouping_sets = |it: &definition::Aggregate<'_>| !it.base.grouping_set_list.is_empty();
    if (aggregates.iter()).any(|it| has_grouping_sets(it) && !it.base.grouping_call_list.is_empty())
    {
        return reject(
            "Unsupported aggregation function in Incremental materialized view: GROUPING.",
        );
    }
    if is_sampled {
        return reject(TABLESAMPLE_OPERATOR);
    }
    let mut operations = definition.operations.iter();
    if let Some((message, _)) = operations.find(|(_, block)| *block == 0) {
        return reject(*message);
    }
    let transforms_aggregate = |transforms: fn(&definition::Ancestors) -> bool| {
        let mut productions = definition.productions.iter();
        productions
            .any(|(ancestors, block)| *block == 0 && !ancestors.aggregated && transforms(ancestors))
    };
    if transforms_aggregate(|ancestors| ancestors.projected_input) {
        return reject(TRANSFORMED_AGGREGATE_OUTPUT);
    }
    if subqueries.iter().any(|block| block.has_table) {
        return reject(
            "Incremental materialized view query contains an unsupported feature (possibly a \
             subquery). Please check if the query follows the allowed query pattern in the \
             documentation.",
        );
    }
    let exists =
        |block: &definition::Block| block.enclosing.subquery == Some(r::SubqueryType::Exists);
    if subqueries.iter().any(exists) {
        return reject(LIMIT_OPERATION);
    }
    if let Some((message, _)) = definition.operations.first() {
        return reject(*message);
    }
    if !subqueries.is_empty() || definition.constant_relation {
        return reject(
            "The query contains an feature that is not supported in incremental materialized \
             views (possibly a subquery or UDF).",
        );
    }
    if transforms_aggregate(|ancestors| ancestors.projected) {
        return reject(TRANSFORMED_AGGREGATE_OUTPUT);
    }
    let normalized = definition.normalized_sources(catalog)?;
    if has_scan(is_unsupported_join) {
        return reject(UNSUPPORTED_JOIN_KIND);
    }
    if non_deterministic {
        return non_deterministic_definition(reached, structured_json);
    }
    if structured_json {
        return reject(STRUCTURED_JSON);
    }
    if aggregates.iter().any(has_grouping_sets) {
        return reject(
            "GROUPING SETS, ROLLUP, and CUBE are not supported in incremental materialized views",
        );
    }
    let multi_level: Vec<_> = reached
        .iter()
        .filter_map(|node| match node.as_expr()? {
            r::Expr::AggregateFunctionCall(call) => call.multi_level.as_ref(),
            _ => None,
        })
        .collect();
    let grouping_keys = (aggregates.iter())
        .flat_map(|aggregate| &aggregate.base.group_by_list)
        .chain(multi_level.iter().flat_map(|it| &it.group_by_list));
    for key in grouping_keys {
        let kind = match key.column.ty {
            Type::Array(_) => "ARRAY",
            Type::Struct(_) => "STRUCT",
            _ => continue,
        };
        if matches!(&key.expr, r::Expr::MakeStruct { .. }) {
            return reject(STRUCT_OPERATION);
        }
        return reject(format!(
            "Group by expression of type {kind} is not supported in incremental materialized views"
        ));
    }
    definition.duplicate_source(catalog)?;
    if transforms_aggregate(|ancestors| ancestors.filtered || ancestors.relational) {
        return reject(TRANSFORMED_AGGREGATE_OUTPUT);
    }
    if normalized.reads_base && normalized.has_unfiltered_cross_join {
        return reject(UNSUPPORTED_JOIN_KIND);
    }
    let is_distinct_union = |scan: &r::Scan| {
        matches!(scan, r::Scan::SetOperation(set)
            if set.op_type == r::SetOperationType::UnionDistinct)
    };
    if !multi_level.is_empty()
        || aggregates.iter().any(|it| it.ancestors.aggregated)
        || has_scan(is_distinct_union)
    {
        return reject(UNSUPPORTED_FEATURE);
    }
    let mut expressions = reached.iter().filter_map(|node| node.as_expr());
    if expressions.any(is_struct_array_aggregation) {
        return reject(STRUCT_OPERATION);
    }
    if !normalized.reads_base {
        return reject(NO_BASE_TABLE);
    }
    definition.hidden_grouping_key(&view.base.output_column_list)
}

const UNSUPPORTED_FEATURE: &str =
    "Incremental materialized view query contains unsupported feature.";
const UNSUPPORTED_JOIN_KIND: &str = "The Incremental materialized view query contains an \
    unsupported kind of join. Only inner joins and left joins are allowed.";
const NO_BASE_TABLE: &str = "Materialized view query must reference at least one base table.";
const STRUCT_OPERATION: &str =
    "Incremental materialized views do not support the Struct operation.";
const TABLESAMPLE_OPERATOR: &str = "Materialized view query cannot use TABLESAMPLE operator.";
const STRUCTURED_JSON: &str =
    "Materialized views may not use the TO_JSON_STRING function with a STRUCT input.";
const TRANSFORMED_AGGREGATE_OUTPUT: &str = "BigQuery does not support incremental materialized \
    views with this query shape. Incremental materialized views with aggregation (an aggregate \
    function or GROUP BY clause) must output the result of the aggregation directly, without \
    further transformation (including but not limited to scalar transformations, filters, joins, \
    and unions).";
const ANALYTIC_OR_OFFSET_OPERATION: &str =
    "Incremental materialized views do not support analytic functions or WITH OFFSET.";
const SORT_OPERATION: &str = "Incremental materialized views do not support the Sort operation.";
const LIMIT_OPERATION: &str = "Incremental materialized views do not support the Limit operation.";

fn calls(nodes: &[Node<'_>], functions: &[BuiltinFunction]) -> bool {
    nodes.iter().any(|node| {
        matches!(node.as_expr(), Some(r::Expr::FunctionCall {
            function: Function::Builtin(function),
            ..
        }) if functions.contains(function))
    })
}

fn is_structured_json(expr: &r::Expr) -> bool {
    let r::Expr::FunctionCall { function, args, .. } = expr else {
        return false;
    };
    *function == Function::Builtin(BuiltinFunction::ToJsonString)
        && args.first().is_some_and(|arg| match arg.ty() {
            Type::Array(element) => matches!(**element, Type::Struct(_)),
            ty => matches!(ty, Type::Struct(_)),
        })
}

fn is_unsupported_join(scan: &r::Scan) -> bool {
    match scan {
        r::Scan::Join(join) => matches!(join.join_type, r::JoinType::Right | r::JoinType::Full),
        r::Scan::SetOperation(set) => !matches!(
            set.op_type,
            r::SetOperationType::UnionAll | r::SetOperationType::UnionDistinct
        ),
        _ => false,
    }
}

fn non_deterministic_definition(reached: &[Node<'_>], structured_json: bool) -> Result<()> {
    reject(if calls(reached, &[BuiltinFunction::SessionUser]) {
        "Materialized views may not use the SESSION_USER function."
    } else if structured_json {
        STRUCTURED_JSON
    } else {
        "Non-deterministic functions are not supported in incremental materialized views."
    })
}

fn direct_aggregate_output_column(mut expr: &r::Expr) -> Option<&r::ResolvedColumn> {
    let mut bindings = Vec::new();
    let mut scope = None;
    loop {
        match expr {
            r::Expr::ColumnRef { column, .. } => return Some(column),
            r::Expr::ArgumentRef { name, .. } => {
                let (function, args, parent): (&dyn UserDefinedFunction, &[r::Expr], _) =
                    *bindings.get(scope?)?;
                let signature = function.signature();
                let index = signature.arguments.iter().position(|argument| {
                    argument
                        .name
                        .as_ref()
                        .is_some_and(|argument| argument.eq_ignore_case(name))
                })?;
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

fn incremental_aggregate_columns(columns: &[r::ComputedColumn]) -> Result<()> {
    for column in columns {
        incremental_aggregation(&column.expr)?;
        if matches!(column.column.ty, Type::Struct(_))
            && !matches!(&column.expr, r::Expr::AggregateFunctionCall(call) if matches!(call.function, Function::UserDefined(_)))
        {
            return reject(UNSUPPORTED_FEATURE);
        }
    }
    Ok(())
}

fn incremental_aggregation(expr: &r::Expr) -> Result<()> {
    use crate::function::BuiltinFunction as B;
    distinct_aggregation(expr)?;
    let r::Expr::AggregateFunctionCall(call) = expr else {
        return Ok(());
    };
    if is_struct_array_aggregation(expr) && !call.order_by_item_list.is_empty() {
        return reject(UNSUPPORTED_FEATURE);
    }
    if matches!(
        call.function,
        Function::Builtin(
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
                | B::KllQuantilesMergePointInt64
        )
    ) {
        let name = call.function.called_name(call.alias).to_lower();
        return reject(format!(
            "Unsupported aggregation function in Incremental materialized view: {name}."
        ));
    }
    Ok(())
}

fn is_struct_array_aggregation(expr: &r::Expr) -> bool {
    matches!(expr, r::Expr::AggregateFunctionCall(call)
        if call.function == Function::Builtin(BuiltinFunction::ArrayAgg)
            && call.having_modifier.is_none()
            && call.multi_level.is_none()
            && matches!(&call.args[..], [input] if matches!(input.ty(), Type::Struct(_))))
}

fn distinct_aggregation(expr: &r::Expr) -> Result<()> {
    let r::Expr::AggregateFunctionCall(call) = expr else {
        return Ok(());
    };
    if !call.distinct {
        return Ok(());
    }
    if call.having_modifier.is_some()
        && call.function == Function::Builtin(BuiltinFunction::AnyValue)
    {
        return Err(Error::unsupported(
            "incremental materialized view ANY_VALUE with DISTINCT and HAVING: BigQuery returns an internal error",
        ));
    }
    let name = call.function.called_name(call.alias).to_lower();
    reject(format!(
        "Incremental materialized views do not support the DISTINCT clause for aggregation function '{name}'."
    ))
}

fn allows_non_incremental(options: &[r::ResolvedOption]) -> Result<bool> {
    let Some(option) = named_option(options, "allow_non_incremental_definition") else {
        return Ok(false);
    };
    match crate::analyzer::folded_constant(&option.value).as_deref() {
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
