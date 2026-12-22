use super::cluster_by::{column_entry, definition_of};
use super::*;
use crate::analyzer::is_constant_expression;
use crate::ascii::AsciiCase as _;
use crate::function::{BuiltinFunction, Function};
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

pub(super) fn partition_by_expression(stmt: &r::Statement) -> Result<()> {
    let Some(created) = Created::of(stmt) else {
        return Ok(());
    };
    let entries = created.partition_by_list;
    if entries.is_empty() {
        return Ok(());
    }
    if entries.len() != 1 {
        return reject(format!(
            "Only a single PARTITION BY expression is supported but found {}",
            entries.len()
        ));
    }
    if partition_expr_allowed(created, &entries[0]) {
        return Ok(());
    }
    reject(if created.declares_schema {
        SCHEMA_PARTITION_BY_MESSAGE
    } else {
        QUERY_PARTITION_BY_MESSAGE
    })
}

pub(super) fn partition_by_identity_column(stmt: &r::Statement) -> Result<()> {
    if let Some(created) = Created::of(stmt)
        && let [r::Expr::FunctionCall { args, .. }] = created.partition_by_list
        && let Some(column) = args.first().and_then(column_entry)
        && definition_of(stmt, column).is_some_and(|definition| definition.identity.is_some())
    {
        return reject_value(format!(
            "Partitioning on identity columns is not supported. Column: {}.",
            column.name
        ));
    }
    Ok(())
}

fn partition_expr_allowed(table: Created<'_>, expr: &r::Expr) -> bool {
    if let Some(column) = column_entry(expr) {
        return column.ty == Type::Date
            && (is_regular_ddl_column(table, column)
                || table.declares_schema && is_ddl_pseudo(table, column, "_partitiondate"));
    }
    let r::Expr::FunctionCall { function, args, .. } = expr else {
        return false;
    };
    match (function, args.as_slice()) {
        (Function::Builtin(BuiltinFunction::Date), [arg]) => {
            column_entry(arg).is_some_and(|column| {
                is_regular_ddl_column(table, column)
                    && matches!(column.ty, Type::Timestamp | Type::Datetime)
                    || table.declares_schema && is_ddl_pseudo(table, column, "_partitiontime")
            })
        }
        (
            Function::Builtin(
                BuiltinFunction::DateTrunc
                | BuiltinFunction::TimestampTrunc
                | BuiltinFunction::DatetimeTrunc,
            ),
            [arg, part],
        ) => {
            let Some(column) = column_entry(arg) else {
                return false;
            };
            if column.ty == Type::Date {
                return is_regular_ddl_column(table, column)
                    && date_part_is(part, &[DateTimestampPart::Month, DateTimestampPart::Year]);
            }
            (is_regular_ddl_column(table, column)
                && matches!(column.ty, Type::Datetime | Type::Timestamp)
                || table.declares_schema && is_ddl_pseudo(table, column, "_partitiontime"))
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
        (Function::Builtin(BuiltinFunction::RangeBucket), [point, boundaries]) => {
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
            function: Function::Builtin(BuiltinFunction::RangeBucket),
            ..
        }]
    )
}

fn generate_array_of_constant_bounds(expr: &r::Expr) -> bool {
    let r::Expr::FunctionCall { function, args, .. } = expr else {
        return false;
    };
    *function == Function::Builtin(BuiltinFunction::GenerateArray)
        && args.iter().all(is_foldable_bound)
}

fn is_foldable_bound(expr: &r::Expr) -> bool {
    is_constant_expression(expr)
        && !r::visit::Node::Expr(expr).descendants().any(|node| {
            matches!(
                node.as_expr(),
                Some(r::Expr::FunctionCall {
                    function: Function::UserDefined(_),
                    ..
                })
            )
        })
}

fn direct_regular_column_of_type(table: Created<'_>, expr: &r::Expr, ty: &Type) -> bool {
    column_entry(expr)
        .is_some_and(|column| column.ty == *ty && is_regular_ddl_column(table, column))
}

fn is_regular_ddl_column(table: Created<'_>, column: &r::ResolvedColumn) -> bool {
    !table
        .pseudo_column_list()
        .iter()
        .any(|pseudo| pseudo.id == column.id)
}

fn is_ddl_pseudo(table: Created<'_>, column: &r::ResolvedColumn, name: &str) -> bool {
    table
        .pseudo_column_list()
        .iter()
        .any(|pseudo| pseudo.id == column.id && pseudo.name.eq_ignore_case(name))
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

fn is_partition_option(lowercase_name: &str) -> bool {
    matches!(
        lowercase_name,
        "require_partition_filter" | "partition_expiration_days"
    )
}

/// The table a statement creates as a clone or copy.
fn clone_or_copy_source(stmt: &r::Statement) -> Option<&r::TableScan> {
    let r::Statement::CreateTable(create) = stmt else {
        return None;
    };
    let mut scan = create
        .clone_from
        .as_deref()
        .or(create.copy_from.as_deref())?;
    if let r::Scan::Filter(filter) = scan {
        scan = &filter.input;
    }
    match scan {
        r::Scan::Table(scan) => Some(scan),
        _ => None,
    }
}

pub(super) fn partition_only_table_options(stmt: &r::Statement) -> Result<()> {
    let Some(Created {
        table: Some(table),
        partition_by_list,
        ..
    }) = Created::of(stmt)
    else {
        return Ok(());
    };
    let is_partitioned = !partition_by_list.is_empty()
        || table
            .like_table
            .as_ref()
            .is_some_and(|like| like.table.is_partitioned());
    if is_partitioned || clone_or_copy_source(stmt).is_some() {
        return Ok(());
    }
    for option in &table.option_list {
        let name = option.name.to_lower();
        if is_partition_option(&name) && !option.value.is_null_literal() {
            return reject(format!(
                "{name} value in table OPTIONS is only supported for a CREATE TABLE statement \
                 with a PARTITION BY clause"
            ));
        }
    }
    Ok(())
}

pub(super) fn clone_or_copy_partition_options(stmt: &r::Statement) -> Result<()> {
    let (Some(source), r::Statement::CreateTable(create)) = (clone_or_copy_source(stmt), stmt)
    else {
        return Ok(());
    };
    if source.table.is_partitioned() {
        return Ok(());
    }
    for option in &create.base.option_list {
        let name = option.name.to_lower();
        if is_partition_option(&name) {
            return reject(format!(
                "Cannot set the {name} option for table {}, which is not partitioned",
                source.table.name()
            ));
        }
    }
    Ok(())
}
