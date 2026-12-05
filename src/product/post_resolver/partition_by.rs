use super::*;
use crate::analyzer::is_constant_expression;
use crate::types::DateTimestampPart;

const SCHEMA_PARTITION_BY_MESSAGE: &str = "PARTITION BY expression must be _PARTITIONDATE, \
    DATE(_PARTITIONTIME), DATE(<timestamp_column>), DATE(<datetime_column>), \
    DATETIME_TRUNC(<datetime_column>, DAY/HOUR/MONTH/YEAR), a DATE column, \
    TIMESTAMP_TRUNC(<timestamp_column>, DAY/HOUR/MONTH/YEAR), \
    DATE_TRUNC(<date_column>, MONTH/YEAR), or RANGE_BUCKET(<int64_column>, \
    GENERATE_ARRAY(<int64_value>, <int64_value>[, <int64_value>]))";

const QUERY_PARTITION_BY_MESSAGE: &str = "PARTITION BY expression must be \
    DATE(<timestamp_column>), DATE(<datetime_column>), \
    DATETIME_TRUNC(<datetime_column>, DAY/HOUR/MONTH/YEAR), a DATE column, \
    TIMESTAMP_TRUNC(<timestamp_column>, DAY/HOUR/MONTH/YEAR), \
    DATE_TRUNC(<date_column>, MONTH/YEAR), or RANGE_BUCKET(<int64_column>, \
    GENERATE_ARRAY(<int64_value>, <int64_value>[, <int64_value>]))";

pub(super) fn partition_by_shape(stmt: &r::Statement) -> Result<()> {
    let Some(created) = PartitionedCreation::of(stmt) else {
        return Ok(());
    };
    let entries = created.partition_by_list();
    if entries.is_empty() {
        return Ok(());
    }
    if entries.len() != 1 {
        return refuse(format!(
            "Only a single PARTITION BY expression is supported but found {}",
            entries.len()
        ));
    }
    if partition_expr_allowed(created, &entries[0]) {
        return Ok(());
    }
    refuse(match created {
        PartitionedCreation::Table(TableCreation::Schema(_) | TableCreation::Load(_)) => {
            SCHEMA_PARTITION_BY_MESSAGE
        }
        PartitionedCreation::Table(TableCreation::Query(_))
        | PartitionedCreation::MaterializedView(_) => QUERY_PARTITION_BY_MESSAGE,
    })
}

fn admits_a_partition_pseudo_column(table: PartitionedCreation<'_>) -> bool {
    matches!(
        table,
        PartitionedCreation::Table(TableCreation::Schema(_) | TableCreation::Load(_))
    )
}

fn partition_expr_allowed(table: PartitionedCreation<'_>, expr: &r::Expr) -> bool {
    if let Some(column) = expr_column(expr) {
        return column.ty == Type::Date
            && (is_regular_ddl_column(table, column)
                || admits_a_partition_pseudo_column(table)
                    && is_ddl_pseudo(table, column, "_partitiondate"));
    }
    let r::Expr::FunctionCall { function, args, .. } = expr else {
        return false;
    };
    match (function, args.as_slice()) {
        (crate::Function::Builtin(crate::BuiltinFunction::Date), [arg]) => expr_column(arg)
            .is_some_and(|column| {
                is_regular_ddl_column(table, column)
                    && matches!(column.ty, Type::Timestamp | Type::Datetime)
                    || admits_a_partition_pseudo_column(table)
                        && is_ddl_pseudo(table, column, "_partitiontime")
            }),
        (
            crate::Function::Builtin(
                crate::BuiltinFunction::DateTrunc
                | crate::BuiltinFunction::TimestampTrunc
                | crate::BuiltinFunction::DatetimeTrunc,
            ),
            [arg, part],
        ) => {
            let Some(column) = expr_column(arg) else {
                return false;
            };
            if column.ty == Type::Date {
                return is_regular_ddl_column(table, column)
                    && date_part_is(part, &[DateTimestampPart::Month, DateTimestampPart::Year]);
            }
            (is_regular_ddl_column(table, column)
                && matches!(column.ty, Type::Datetime | Type::Timestamp)
                || admits_a_partition_pseudo_column(table)
                    && is_ddl_pseudo(table, column, "_partitiontime"))
                && date_part_is(
                    part,
                    &[
                        DateTimestampPart::Day,
                        DateTimestampPart::Hour,
                        DateTimestampPart::Month,
                        DateTimestampPart::Year,
                    ],
                )
        }
        (crate::Function::Builtin(crate::BuiltinFunction::RangeBucket), [point, boundaries]) => {
            direct_regular_column_of_type(table, point, &Type::Int64)
                && generate_array_of_constant_bounds(boundaries)
        }
        _ => false,
    }
}

pub(super) fn partitions_by_integer_range(entries: &[r::Expr]) -> bool {
    matches!(
        entries,
        [r::Expr::FunctionCall {
            function: crate::Function::Builtin(crate::BuiltinFunction::RangeBucket),
            ..
        }]
    )
}

fn generate_array_of_constant_bounds(expr: &r::Expr) -> bool {
    let r::Expr::FunctionCall { function, args, .. } = expr else {
        return false;
    };
    *function == crate::Function::Builtin(crate::BuiltinFunction::GenerateArray)
        && args.iter().all(is_foldable_bound)
}

fn is_foldable_bound(expr: &r::Expr) -> bool {
    is_constant_expression(expr)
        && !r::visit::Node::Expr(expr).descendants().any(|node| {
            matches!(
                node.as_expr(),
                Some(r::Expr::FunctionCall {
                    function: crate::Function::UserDefined(_),
                    ..
                })
            )
        })
}

fn expr_column(expr: &r::Expr) -> Option<&r::ResolvedColumn> {
    match expr {
        r::Expr::ColumnRef { column, .. } => Some(column),
        _ => None,
    }
}

fn direct_regular_column_of_type(
    table: PartitionedCreation<'_>,
    expr: &r::Expr,
    ty: &Type,
) -> bool {
    expr_column(expr).is_some_and(|column| column.ty == *ty && is_regular_ddl_column(table, column))
}

fn is_regular_ddl_column(table: PartitionedCreation<'_>, column: &r::ResolvedColumn) -> bool {
    !table
        .pseudo_column_list()
        .iter()
        .any(|pseudo| pseudo.id == column.id)
}

fn is_ddl_pseudo(table: PartitionedCreation<'_>, column: &r::ResolvedColumn, name: &str) -> bool {
    table
        .pseudo_column_list()
        .iter()
        .any(|pseudo| pseudo.id == column.id && pseudo.name.eq_ignore_ascii_case(name))
}

fn date_part_is(expr: &r::Expr, allowed: &[DateTimestampPart]) -> bool {
    matches!(
        expr,
        r::Expr::Literal {
            value: r::Value::DatePart(part),
            ..
        } if allowed.contains(part)
    )
}

fn is_a_partition_option(lowercase_name: &str) -> bool {
    matches!(
        lowercase_name,
        "require_partition_filter" | "partition_expiration_days"
    )
}

fn creates_a_partitioned_table(table: TableCreation<'_>) -> bool {
    !table.partition_by_list().is_empty()
        || table
            .base()
            .like_table
            .as_ref()
            .is_some_and(|like| like.table.is_partitioned())
}

pub(super) fn partition_only_table_options(stmt: &r::Statement) -> Result<()> {
    let Some(table) = TableCreation::of(stmt) else {
        return Ok(());
    };
    if table.clone_or_copy_source().is_some() {
        return Ok(());
    }
    if creates_a_partitioned_table(table) {
        return Ok(());
    }
    for option in &table.base().option_list {
        let name = option.name.to_ascii_lowercase();
        if is_a_partition_option(&name) && !option.value.is_null_literal() {
            return refuse(format!(
                "{name} value in table OPTIONS is only supported for a CREATE TABLE statement \
                 with a PARTITION BY clause"
            ));
        }
    }
    Ok(())
}

pub(super) fn clone_or_copy_partition_options(stmt: &r::Statement) -> Result<()> {
    let Some(table) = TableCreation::of(stmt) else {
        return Ok(());
    };
    let Some(source) = table.clone_or_copy_source() else {
        return Ok(());
    };
    if source.table.is_partitioned() {
        return Ok(());
    }
    for option in &table.base().option_list {
        let name = option.name.to_ascii_lowercase();
        if is_a_partition_option(&name) {
            return refuse(format!(
                "Cannot set the {name} option for table {}, which is not partitioned",
                source.table.name()
            ));
        }
    }
    Ok(())
}
