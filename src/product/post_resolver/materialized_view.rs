use super::*;
mod definition;

pub(super) fn evaluate_options(
    stmt: &mut r::Statement,
    catalog: Option<&dyn crate::Catalog>,
) -> Result<()> {
    let (r::Statement::CreateMaterializedView(view), Some(catalog)) = (stmt, catalog) else {
        return Ok(());
    };
    if let Some(query) = &view.base.query {
        crate::product::materialized_view_sources::read_resolved(query, catalog)?;
    }
    for option in &mut view.base.option_list {
        if option.name.eq_ignore_ascii_case("kms_key_name") {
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
    let named = |name: &str| {
        view.base
            .option_list
            .iter()
            .find(|option| option.name.eq_ignore_ascii_case(name))
            .map(|option| &option.value)
    };
    if !allows_non_incremental(&view.base.option_list)? {
        return Ok(());
    }
    match named("max_staleness") {
        None => refuse("The max_staleness must be set for non-incremental materialized views."),
        Some(value) if is_a_written_interval(value) => Ok(()),
        Some(_) => Err(Error::unsupported(
            "a non-incremental materialized view whose max_staleness is not a written INTERVAL",
        )),
    }
}

fn is_a_written_interval(value: &r::Expr) -> bool {
    let non_null_literal =
        |arg: &r::Expr| matches!(arg, r::Expr::Literal { value, .. } if *value != r::Value::Null);
    match value {
        r::Expr::Literal { value, .. } => matches!(value, r::Value::Interval { .. }),
        r::Expr::FunctionCall { function, args, .. } => {
            matches!(
                function,
                crate::Function::Builtin(crate::BuiltinFunction::InternalInterval)
            ) && args.iter().all(non_null_literal)
        }
        _ => false,
    }
}

pub(super) fn materialized_view_operations(
    stmt: &r::Statement,
    catalog: Option<&dyn crate::Catalog>,
) -> Result<()> {
    use r::visit::Node;
    let r::Statement::CreateMaterializedView(view) = stmt else {
        return Ok(());
    };
    let Some(query) = view.base.query.as_ref().filter(|_| !view.base.recursive) else {
        return Ok(());
    };
    let non_incremental = allows_non_incremental(&view.base.option_list)?;
    if non_incremental && ordered_output(query) {
        return refuse(
            "Materialized views do not support ordered output and may not have a top-level ORDER BY clause. Common alternatives are clustering or filtering on ROW_NUMBER().",
        );
    }
    let bodies = definition::view_bodies(query, catalog)?;
    let definition = definition::Definition::collect(query, &bodies, catalog)?;
    let written = definition::written_sources(query, &bodies, catalog);
    if written.iter().any(|(node, _)| matches!(node.as_scan(), Some(r::Scan::Table(table)) if table.table.kind() == Some(crate::catalog::TableKind::Snapshot))) {
        return refuse("Materialized views can only reference native tables or BigLake external tables with cached metadata enabled or Iceberg external tables.");
    }
    if !definition.blocks[0].has_table
        && !definition.blocks.iter().any(|block| {
            matches!(
                block.kind,
                Some(r::SubqueryType::Array | r::SubqueryType::In)
            )
        })
    {
        return refuse(NO_BASE_TABLE);
    }
    if let Some((tvf, stored)) = written
        .iter()
        .copied()
        .find_map(|(node, stored)| match node {
            r::visit::Node::Scan(r::Scan::Tvf(tvf)) => Some((tvf, stored)),
            _ => None,
        })
    {
        definition.duplicate_source()?;
        let name = match &tvf.tvf {
            r::TableValuedFunctionIdentity::Builtin(function) => function.name().to_owned(),
            r::TableValuedFunctionIdentity::Catalog(function) => stored
                .then(|| {
                    catalog.and_then(|catalog| catalog.canonical_table_function_name(&**function))
                })
                .flatten()
                .unwrap_or_else(|| function.name_path().join(".")),
            r::TableValuedFunctionIdentity::GraphExpand(_) => {
                return Err(Error::unsupported(
                    "a graph table function in a materialized view",
                ));
            }
        };
        return refuse(format!(
            "Materialized view may not reference TVFs. Referenced '{name}'."
        ));
    }
    let reached = &definition.nodes;
    let structured_json = reached.iter().any(|node| {
        matches!(node, Node::Expr(r::Expr::FunctionCall { function, args, .. })
        if *function == crate::Function::Builtin(crate::BuiltinFunction::ToJsonString)
            && args.first().is_some_and(|arg| match arg.ty() {
                Type::Struct(_) => true,
                Type::Array(element) => matches!(element.as_ref(), Type::Struct(_)),
                _ => false,
            }))
    });
    let nondeterministic = reached.iter().any(|node| {
        matches!(
            node,
            Node::Expr(r::Expr::FunctionCall {
                function: crate::Function::Builtin(
                    crate::BuiltinFunction::Rand | crate::BuiltinFunction::GenerateUuid
                ),
                ..
            })
        )
    });
    let has_aggregation = !definition.aggregates.is_empty()
        || definition.blocks.len() > 1
        || definition.set_operation
        || reached
            .iter()
            .any(|node| matches!(node, Node::Scan(r::Scan::Pivot(_))));
    if !non_incremental && nondeterministic && has_aggregation {
        return nondeterministic_definition(reached, structured_json);
    }
    for (name, written, block) in &definition.samples {
        let repeated = definition
            .sources
            .iter()
            .filter(|(source, _)| source == name)
            .count()
            > 1;
        let mut ancestor = Some(*block);
        let mut in_subquery = false;
        while let Some(index) = ancestor {
            in_subquery |= definition.blocks[index].kind == Some(r::SubqueryType::In);
            ancestor = definition.blocks[index].parent;
        }
        if repeated || in_subquery {
            return refuse(format!(
                "Sampling of table {written} not supported. Possible reasons: (1) sampled table referenced more than once or (2) sampling used inside IN subquery."
            ));
        }
    }
    let sampled = reached
        .iter()
        .any(|node| matches!(node, Node::Scan(r::Scan::Sample(_))));
    if non_incremental {
        return if sampled {
            refuse(TABLESAMPLE_OPERATOR)
        } else {
            Ok(())
        };
    }
    if structured_json
        && definition
            .aggregates
            .iter()
            .any(|aggregate| aggregate.block == 0 && !aggregate.ancestors.indirect)
    {
        return refuse(STRUCTURED_JSON);
    }
    for aggregate in &definition.aggregates {
        if aggregate.block == 0 && !aggregate.ancestors.indirect {
            incremental_aggregate_columns(&aggregate.scan.base.aggregate_list)?;
        }
    }
    let early_subquery = definition.blocks.iter().rev().find(|block| {
        matches!(
            block.kind,
            Some(r::SubqueryType::Array | r::SubqueryType::In)
        )
    });
    if let Some(block) = early_subquery {
        return match block.kind {
            Some(r::SubqueryType::Array) => refuse(ARRAY_SUBQUERY),
            _ => refuse(
                "Incremental materialized view query contains an unsupported feature: possibly contains a subquery or references multiple tables. Please check if the query follows the allowed query pattern in the documentation.",
            ),
        };
    }
    if structured_json && has_aggregation {
        return refuse(STRUCTURED_JSON);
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
    if definition.aggregates.iter().any(|aggregate| {
        !aggregate.scan.base.grouping_set_list.is_empty()
            && !aggregate.scan.base.grouping_call_list.is_empty()
    }) {
        return refuse(
            "Unsupported aggregation function in Incremental materialized view: GROUPING.",
        );
    }
    if sampled {
        return refuse(TABLESAMPLE_OPERATOR);
    }
    for (message, block) in &definition.operations {
        if *block == 0 {
            return refuse(*message);
        }
    }
    let projected = definition
        .productions
        .iter()
        .any(|(ancestors, block)| *block == 0 && ancestors.projected && !ancestors.aggregated);
    if definition
        .productions
        .iter()
        .any(|(ancestors, block)| *block == 0 && ancestors.projected_input && !ancestors.aggregated)
    {
        return refuse(TRANSFORMED_AGGREGATE_OUTPUT);
    }
    if definition
        .blocks
        .iter()
        .skip(1)
        .any(|block| block.has_table)
    {
        return refuse(
            "Incremental materialized view query contains an unsupported feature (possibly a subquery). Please check if the query follows the allowed query pattern in the documentation.",
        );
    }
    if definition
        .blocks
        .iter()
        .skip(1)
        .any(|block| block.kind == Some(r::SubqueryType::Exists))
    {
        return refuse(LIMIT_OPERATION);
    }
    if let Some((message, _)) = definition.operations.first() {
        return refuse(*message);
    }
    if definition.blocks.len() > 1 || definition.constant_relation {
        return refuse(
            "The query contains an feature that is not supported in incremental materialized views (possibly a subquery or UDF).",
        );
    }
    if projected {
        return refuse(TRANSFORMED_AGGREGATE_OUTPUT);
    }
    let aggregates = &definition.aggregates;
    let normalized = definition.normalized_sources(catalog)?;
    if definition.refused_join {
        return refuse(UNSUPPORTED_JOIN_KIND);
    }
    if nondeterministic {
        return nondeterministic_definition(reached, structured_json);
    }
    if structured_json {
        return refuse(STRUCTURED_JSON);
    }
    if aggregates
        .iter()
        .any(|aggregate| !aggregate.scan.base.grouping_set_list.is_empty())
    {
        return refuse(
            "GROUPING SETS, ROLLUP, and CUBE are not supported in incremental materialized views",
        );
    }
    let multi_level: Vec<_> = reached
        .iter()
        .filter_map(|node| match node {
            Node::Expr(r::Expr::AggregateFunctionCall(call)) => call.multi_level.as_ref(),
            _ => None,
        })
        .collect();
    for key in aggregates
        .iter()
        .map(|aggregate| &aggregate.scan.base.group_by_list)
        .chain(multi_level.iter().map(|grouping| &grouping.group_by_list))
        .flatten()
    {
        let kind = match key.column.ty {
            Type::Array(_) => "ARRAY",
            Type::Struct(_) => "STRUCT",
            _ => continue,
        };
        if matches!(&key.expr, r::Expr::MakeStruct { .. }) {
            return refuse(STRUCT_OPERATION);
        }
        return refuse(format!(
            "Group by expression of type {kind} is not supported in incremental materialized views"
        ));
    }
    definition.duplicate_source()?;
    if definition.productions.iter().any(|(ancestors, block)| {
        *block == 0 && (ancestors.filtered || ancestors.relational) && !ancestors.aggregated
    }) {
        return refuse(TRANSFORMED_AGGREGATE_OUTPUT);
    }
    if normalized.reads_base && normalized.refused_cross_join {
        return refuse(UNSUPPORTED_JOIN_KIND);
    }
    if aggregates
        .iter()
        .any(|aggregate| aggregate.ancestors.aggregated)
        || !multi_level.is_empty()
        || definition.distinct_union
    {
        return refuse(UNSUPPORTED_FEATURE);
    }
    if reached
        .iter()
        .any(|node| node.as_expr().and_then(struct_array_aggregation).is_some())
    {
        return refuse(STRUCT_OPERATION);
    }
    if !normalized.reads_base {
        return refuse(NO_BASE_TABLE);
    }
    definition.hidden_grouping_key(&view.base.output_column_list)
}

const UNSUPPORTED_FEATURE: &str =
    "Incremental materialized view query contains unsupported feature.";
const UNSUPPORTED_JOIN_KIND: &str = "The Incremental materialized view query contains an unsupported kind of join. Only inner joins and left joins are allowed.";
const NO_BASE_TABLE: &str = "Materialized view query must reference at least one base table.";
const STRUCT_OPERATION: &str =
    "Incremental materialized views do not support the Struct operation.";
const TABLESAMPLE_OPERATOR: &str = "Materialized view query cannot use TABLESAMPLE operator.";
const ARRAY_SUBQUERY: &str = "Incremental materialized views may not use the ARRAY function.";
const STRUCTURED_JSON: &str =
    "Materialized views may not use the TO_JSON_STRING function with a STRUCT input.";
const TRANSFORMED_AGGREGATE_OUTPUT: &str = "BigQuery does not support incremental materialized views with this query shape. Incremental materialized views with aggregation (an aggregate function or GROUP BY clause) must output the result of the aggregation directly, without further transformation (including but not limited to scalar transformations, filters, joins, and unions).";
const ANALYTIC_OR_OFFSET_OPERATION: &str =
    "Incremental materialized views do not support analytic functions or WITH OFFSET.";
const SORT_OPERATION: &str = "Incremental materialized views do not support the Sort operation.";
const LIMIT_OPERATION: &str = "Incremental materialized views do not support the Limit operation.";

fn nondeterministic_definition(
    reached: &[r::visit::Node<'_>],
    structured_json: bool,
) -> Result<()> {
    if reached.iter().any(|node| {
        matches!(
            node,
            r::visit::Node::Expr(r::Expr::FunctionCall {
                function: crate::Function::Builtin(crate::BuiltinFunction::SessionUser),
                ..
            })
        )
    }) {
        return refuse("Materialized views may not use the SESSION_USER function.");
    }
    if structured_json {
        return refuse(STRUCTURED_JSON);
    }
    refuse("Non-deterministic functions are not supported in incremental materialized views.")
}

fn direct_aggregate_output_column(mut expr: &r::Expr) -> Option<&r::ResolvedColumn> {
    let mut bindings = Vec::new();
    let mut scope = None;
    loop {
        match expr {
            r::Expr::ColumnRef { column, .. } => return Some(column),
            r::Expr::ArgumentRef { name, .. } => {
                let (function, args, parent): (&dyn crate::UserDefinedFunction, &[r::Expr], _) =
                    *bindings.get(scope?)?;
                let signature = function.signatures().first()?;
                let index = signature.arguments.iter().position(|argument| {
                    argument
                        .name
                        .as_ref()
                        .is_some_and(|argument| argument.eq_ignore_ascii_case(name))
                })?;
                expr = args.get(index)?;
                scope = parent;
            }
            r::Expr::FunctionCall {
                function: crate::Function::UserDefined(function),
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
            r::Expr::CatalogColumnRef { .. }
            | r::Expr::Literal { .. }
            | r::Expr::FunctionCall { .. }
            | r::Expr::AggregateFunctionCall(_)
            | r::Expr::ArrayAggregate(_)
            | r::Expr::AnalyticFunctionCall(_)
            | r::Expr::Parameter { .. }
            | r::Expr::Constant { .. }
            | r::Expr::SystemVariable { .. }
            | r::Expr::Cast { .. }
            | r::Expr::MakeStruct { .. }
            | r::Expr::MakeProto { .. }
            | r::Expr::GetStructField { .. }
            | r::Expr::GetProtoField { .. }
            | r::Expr::GetJsonField { .. }
            | r::Expr::SubqueryExpr(_)
            | r::Expr::WithExpr(_)
            | r::Expr::GraphGetElementProperty(_) => return None,
        }
    }
}

fn incremental_aggregate_columns(columns: &[r::ComputedColumn]) -> Result<()> {
    for column in columns {
        incremental_aggregation(&column.expr)?;
        if matches!(column.column.ty, Type::Struct(_))
            && !matches!(&column.expr, r::Expr::AggregateFunctionCall(call) if matches!(call.function, crate::Function::UserDefined(_)))
        {
            return refuse(UNSUPPORTED_FEATURE);
        }
    }
    Ok(())
}

fn incremental_aggregation(expr: &r::Expr) -> Result<()> {
    use crate::BuiltinFunction as B;
    distinct_aggregation(expr)?;
    let r::Expr::AggregateFunctionCall(call) = expr else {
        return Ok(());
    };
    if struct_array_aggregation(expr).is_some() && !call.order_by_item_list.is_empty() {
        return refuse(UNSUPPORTED_FEATURE);
    }
    if matches!(
        call.function,
        crate::Function::Builtin(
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
        let name = call
            .written_alias
            .echoed_name(&call.function)
            .to_ascii_lowercase();
        return refuse(format!(
            "Unsupported aggregation function in Incremental materialized view: {name}."
        ));
    }
    Ok(())
}

fn struct_array_aggregation(expr: &r::Expr) -> Option<&r::AggregateCall> {
    let r::Expr::AggregateFunctionCall(call) = expr else {
        return None;
    };
    (call.function == crate::Function::Builtin(crate::BuiltinFunction::ArrayAgg)
        && call.having_modifier.is_none()
        && call.multi_level.is_none()
        && matches!(call.args.as_slice(), [input] if matches!(input.ty(), Type::Struct(_))))
    .then_some(call)
}

fn distinct_aggregation(expr: &r::Expr) -> Result<()> {
    let r::Expr::AggregateFunctionCall(call) = expr else {
        return Ok(());
    };
    if !call.distinct {
        return Ok(());
    }
    if call.having_modifier.is_some()
        && call.function == crate::Function::Builtin(crate::BuiltinFunction::AnyValue)
    {
        return Err(Error::unsupported(
            "incremental materialized view ANY_VALUE with DISTINCT and HAVING: the service returns an internal error",
        ));
    }
    let name = call
        .written_alias
        .echoed_name(&call.function)
        .to_ascii_lowercase();
    refuse(format!(
        "Incremental materialized views do not support the DISTINCT clause for aggregation function '{name}'."
    ))
}

fn allows_non_incremental(options: &[r::ResolvedOption]) -> Result<bool> {
    let Some(option) = options.iter().find(|option| {
        option
            .name
            .eq_ignore_ascii_case("allow_non_incremental_definition")
    }) else {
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
