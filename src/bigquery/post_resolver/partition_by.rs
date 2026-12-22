use super::cluster_by::{column_entry, definition_of};
use super::*;
use crate::analyzer::is_constant_expression;
use crate::bigquery::option_setting::{option_of_unpartitioned_table, partition_options};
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

pub(super) fn partition_by_expression(created: Created<'_>) -> Result<()> {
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

fn partition_expr_allowed(created: Created<'_>, expr: &r::Expr) -> bool {
    use BuiltinFunction as B;
    use DateTimestampPart as P;
    let names = |column: &r::ResolvedColumn, pseudo_column: &str| {
        let mut pseudo_columns = created.pseudo_column_list().iter();
        match pseudo_columns.find(|pseudo| pseudo.id == column.id) {
            Some(pseudo) => created.declares_schema && pseudo.name.eq_ignore_case(pseudo_column),
            None => true,
        }
    };
    if let Some(column) = column_entry(expr) {
        return column.ty == Type::Date && names(column, "_partitiondate");
    }
    let r::Expr::FunctionCall {
        function: Function::Builtin(function),
        args,
        ..
    } = expr
    else {
        return false;
    };
    let Some(column) = args.first().and_then(column_entry) else {
        return false;
    };
    names(column, "_partitiontime")
        && match (function, &column.ty, &args[1..]) {
            (B::Date, Type::Timestamp | Type::Datetime, []) => true,
            (B::DateTrunc | B::TimestampTrunc | B::DatetimeTrunc, Type::Date, [part]) => {
                date_part_is(part, &[P::Month, P::Year])
            }
            (
                B::DateTrunc | B::TimestampTrunc | B::DatetimeTrunc,
                Type::Datetime | Type::Timestamp,
                [part],
            ) => date_part_is(part, &[P::Day, P::Hour, P::Month, P::Year]),
            (B::RangeBucket, Type::Int64, [boundaries]) => {
                generate_array_of_constant_bounds(boundaries)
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
        && (args.iter())
            .all(|bound| is_constant_expression(bound) && !calls_a_user_defined_function(bound))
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

/// The table that a clone or copy is made of.
fn clone_or_copy_source(create: &r::CreateTableStmt) -> Option<&r::TableScan> {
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

pub(super) fn partition_only_table_options(
    stmt: &r::Statement,
    table: &r::CreateTableBase,
    partition_by_list: &[r::Expr],
) -> Result<()> {
    let is_a_clone_or_copy = matches!(stmt, r::Statement::CreateTable(create)
        if clone_or_copy_source(create).is_some());
    let is_partitioned = !partition_by_list.is_empty()
        || table
            .like_table
            .as_ref()
            .is_some_and(|like| like.table.is_partitioned());
    if is_partitioned || is_a_clone_or_copy {
        return Ok(());
    }
    let mut options = partition_options(&table.option_list);
    let set = options.find(|(option, _)| !option.value.is_null_literal());
    reject_if(set.map(|(_, name)| {
        format!(
            "{name} value in table OPTIONS is only supported for a CREATE TABLE statement with a \
             PARTITION BY clause"
        )
    }))
}

pub(super) fn clone_or_copy_partition_options(create: &r::CreateTableStmt) -> Result<()> {
    let Some(source) = clone_or_copy_source(create) else {
        return Ok(());
    };
    if source.table.is_partitioned() {
        return Ok(());
    }
    let error = option_of_unpartitioned_table(&create.base.option_list, source.table.name());
    error.map_or(Ok(()), Err)
}
