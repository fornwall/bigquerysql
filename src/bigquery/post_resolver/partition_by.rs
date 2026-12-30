use super::cluster_by::column_entry;
use super::*;
use crate::Catalog;
use crate::analyzer::is_constant_expression;
use crate::bigquery::option_setting::{option_of_unpartitioned_table, partition_options};
use crate::column_schema::PartitionKind;
use crate::types::DateTimestampPart;

const SCHEMA_PARTITION_BY_MESSAGE: &str = "PARTITION BY expression must be _PARTITIONDATE, DATE(_PARTITIONTIME), \
     DATE(<timestamp_column>), DATE(<datetime_column>), DATETIME_TRUNC(<datetime_column>, \
     DAY/HOUR/MONTH/YEAR), a DATE column, TIMESTAMP_TRUNC(<timestamp_column>, \
     DAY/HOUR/MONTH/YEAR), DATE_TRUNC(<date_column>, MONTH/YEAR), or RANGE_BUCKET(<int64_column>, \
     GENERATE_ARRAY(<int64_value>, <int64_value>[, <int64_value>]))";

const QUERY_PARTITION_BY_MESSAGE: &str = "PARTITION BY expression must be DATE(<timestamp_column>), DATE(<datetime_column>), \
     DATETIME_TRUNC(<datetime_column>, DAY/HOUR/MONTH/YEAR), a DATE column, \
     TIMESTAMP_TRUNC(<timestamp_column>, DAY/HOUR/MONTH/YEAR), DATE_TRUNC(<date_column>, \
     MONTH/YEAR), or RANGE_BUCKET(<int64_column>, GENERATE_ARRAY(<int64_value>, <int64_value>[, \
     <int64_value>]))";

pub(super) fn partition_by_expression(created: Created<'_>) -> Result<()> {
    let entries = created.partition_by_list;
    if entries.is_empty() {
        return Ok(());
    }
    if entries.len() != 1 {
        reject!(
            "Only a single PARTITION BY expression is supported but found {}",
            entries.len()
        );
    }
    let names = |column: &r::ResolvedColumn, pseudo_column: &str| {
        created.pseudo_column(column).is_none_or(|pseudo| {
            created.declares_schema() && pseudo.name.eq_ignore_case(pseudo_column)
        })
    };
    if partition_by(&entries[0], names).is_some() {
        return Ok(());
    }
    if created.declares_schema() {
        reject!("{SCHEMA_PARTITION_BY_MESSAGE}");
    }
    reject!("{QUERY_PARTITION_BY_MESSAGE}")
}

pub(super) fn partition_by_identity_column(created: Created<'_>) -> Result<()> {
    if let [r::Expr::FunctionCall { args, .. }] = created.partition_by_list
        && let Some(column) = args.first().and_then(column_entry)
        && (created.definition_of(column)).is_some_and(|definition| definition.identity.is_some())
    {
        return reject_value(format!(
            "Partitioning on identity columns is not supported. Column: {}.",
            column.name
        ));
    }
    Ok(())
}

/// What a `PARTITION BY` expression divides a table by.
pub(super) enum PartitionBy<'a> {
    Time(DateTimestampPart),
    /// The arguments of `GENERATE_ARRAY`.
    Range(&'a [r::Expr]),
}

impl PartitionBy<'_> {
    /// Whether this divides a table by `column` as `kind` does, or `None` where the catalog does
    /// not evaluate the bounds of a range.
    pub(super) fn is(
        &self,
        column: &str,
        kind: &PartitionKind,
        values: &mut OptionValueChecker<'_>,
    ) -> Result<Option<bool>> {
        Ok(Some(match (self, kind) {
            (
                PartitionBy::Range(bounds),
                PartitionKind::IntegerRange {
                    column: partitioned,
                    start,
                    end,
                    interval,
                },
            ) => {
                let Some(range) = range_of(bounds, values)? else {
                    return Ok(None);
                };
                column.eq_ignore_case(partitioned) && range == [*start, *end, *interval]
            }
            (
                PartitionBy::Time(part),
                PartitionKind::TimeColumn {
                    column: partitioned,
                    granularity,
                },
            ) => column.eq_ignore_case(partitioned) && part.name() == granularity.rest_name(),
            (PartitionBy::Time(part), PartitionKind::IngestionTime { granularity }) => {
                ["_partitiontime", "_partitiondate"]
                    .iter()
                    .any(|pseudo_column| column.eq_ignore_case(pseudo_column))
                    && part.name() == granularity.rest_name()
            }
            _ => false,
        }))
    }
}

/// The start, end and interval of a range, or `None` where the catalog does not evaluate them.
pub(super) fn range_of(
    bounds: &[r::Expr],
    values: &mut OptionValueChecker<'_>,
) -> Result<Option<[i64; 3]>> {
    let mut range = [0, 0, 1];
    for (bound, value) in bounds.iter().zip(&mut range) {
        match values.constant(bound)?.as_deref() {
            Some(r::Value::Int64(evaluated)) => *value = *evaluated,
            _ => return Ok(None),
        }
    }
    Ok(Some(range))
}

/// The column that `expr` partitions by, and how, where `names` tells whether a column may stand for
/// the pseudo-column of the given name. `None` if BigQuery does not partition by such an expression.
pub(super) fn partition_by(
    expr: &r::Expr,
    names: impl Fn(&r::ResolvedColumn, &str) -> bool,
) -> Option<(&r::ResolvedColumn, PartitionBy<'_>)> {
    use DateTimestampPart as P;
    if let Some(column) = column_entry(expr) {
        let is_a_partition = column.ty == Type::Date && names(column, "_partitiondate");
        return is_a_partition.then_some((column, PartitionBy::Time(P::Day)));
    }
    let (function, args) = expr.as_builtin_call()?;
    let (column, args) = args.split_first()?;
    let column = column_entry(column).filter(|column| names(column, "_partitiontime"))?;
    let by = match (function, &column.ty, args) {
        (B::Date, Type::Timestamp | Type::Datetime, []) => PartitionBy::Time(P::Day),
        (B::DateTrunc | B::TimestampTrunc | B::DatetimeTrunc, ty, [part]) => {
            let parts: &[P] = match ty {
                Type::Date => &[P::Month, P::Year],
                Type::Datetime | Type::Timestamp => &[P::Day, P::Hour, P::Month, P::Year],
                _ => return None,
            };
            PartitionBy::Time(date_part(part).filter(|part| parts.contains(part))?)
        }
        (B::RangeBucket, Type::Int64, [boundaries]) => {
            PartitionBy::Range(generate_array_of_constant_bounds(boundaries)?)
        }
        _ => return None,
    };
    Some((column, by))
}

/// The clause of `LOAD DATA` that names the one partition to load, and the column that divides the
/// table: by `PARTITION BY`, or as the table exists.
pub(super) fn loaded_partitions(load: &r::LoadDataStmt, catalog: &dyn Catalog) -> Result<()> {
    let Some(partitions) = &load.partitions else {
        return Ok(());
    };
    let path = Vec::from_iter(load.base.name_path.iter().map(String::as_str));
    let existing;
    let partition_column = match &load.partition_by_list[..] {
        [entry, ..] => partition_by(entry, |_, _| true).map(|(column, _)| &*column.name),
        [] => {
            existing = catalog.find_table(&path).ok();
            let partitioning = existing
                .as_ref()
                .and_then(|table| table.partitioning.as_ref());
            partitioning.map(|kind| match kind {
                PartitionKind::IngestionTime { .. } => "_partitiontime",
                PartitionKind::TimeColumn { column, .. }
                | PartitionKind::IntegerRange { column, .. } => column,
            })
        }
    };
    let Some(partition_column) = partition_column else {
        reject!("PARTITIONS clause can only be used with partitioned table.");
    };
    let sides = match partitions.filter.as_builtin_call() {
        Some((B::InternalEqual, args)) => column_entry(&args[0]).zip(args[1].as_literal()),
        _ => None,
    };
    let Some((column, partition)) = sides else {
        reject!("PARTITIONS clause expects (<partition_column> = <partition_id>).");
    };
    if *partition == r::Value::Null {
        reject!("Invalid partition filter. Expects non-NULL partition id.");
    }
    let column = &column.name;
    if matches!(partition_column, "_partitiontime" | "_partitiondate") {
        if !matches!(&**column, "_partitiontime" | "_partitiondate") {
            reject!("PARTITIONS expects _PARTITIONTIME or _PARTITIONDATE, but got {column}.");
        }
    } else if !column.eq_ignore_case(partition_column) {
        reject!(
            "PARTITIONS column name {column} does not match table partition column \
             {partition_column}."
        );
    }
    Ok(())
}

pub(super) fn partitions_by_integer_range(entries: &[r::Expr]) -> bool {
    matches!(entries, [entry]
        if matches!(entry.as_builtin_call(), Some((B::RangeBucket, _))))
}

fn generate_array_of_constant_bounds(expr: &r::Expr) -> Option<&[r::Expr]> {
    let (function, args) = expr.as_builtin_call()?;
    let is_constant = |bound: &r::Expr| {
        let is_refused = |called: &Function| {
            matches!(called, Function::UserDefined(_)) || is_session_user(called)
        };
        is_constant_expression(bound) && !calls(bound, is_refused)
    };
    (function == B::GenerateArray && args.iter().all(is_constant)).then_some(args)
}

pub(super) fn date_part(expr: &r::Expr) -> Option<DateTimestampPart> {
    match expr.as_literal() {
        Some(r::Value::DatePart(part)) => Some(*part),
        _ => None,
    }
}

/// Refuses the options that only a partitioned table takes on one that is not.
pub(super) fn partition_only_table_options(
    created: Created<'_>,
    table: &r::CreateTableBase,
    values: &mut OptionValueChecker<'_>,
) -> Result<()> {
    let like = table.like_table.as_ref();
    if !created.partition_by_list.is_empty()
        || like.is_some_and(|like| like.table.partitioning.is_some())
        || created.is_clone_or_copy()
    {
        return Ok(());
    }
    for (option, name) in partition_options(&table.option_list) {
        if values.constant(&option.value)?.as_deref() != Some(&r::Value::Null) {
            reject!(
                "{name} value in table OPTIONS is only supported for a CREATE TABLE statement with \
                 a PARTITION BY clause"
            );
        }
    }
    Ok(())
}

/// Refuses the filter of a `CLONE` or `COPY`, which is to choose the partitions of `source`.
pub(super) fn whole_source(source: &r::Scan, clause: &str) -> Result<()> {
    if matches!(source, r::Scan::Filter(_)) {
        reject!("CREATE TABLE {clause} from partition not supported");
    }
    Ok(())
}

pub(super) fn clone_or_copy(create: &r::CreateTableStmt) -> Result<()> {
    let (source, clause) = match (&create.clone_from, &create.copy_from) {
        (Some(source), _) => (source, "CLONE"),
        (None, Some(source)) => (source, "COPY"),
        (None, None) => return Ok(()),
    };
    whole_source(source, clause)?;
    let r::Scan::Table(source) = &**source else {
        return Ok(());
    };
    if source.table.partitioning.is_some() {
        return Ok(());
    }
    let error = option_of_unpartitioned_table(&create.base.option_list, &source.table.name);
    error.map_or(Ok(()), Err)
}
