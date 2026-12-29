//! How an incremental materialized view may be partitioned and clustered: BigQuery refreshes each
//! partition of the view from the same partition of its table.

use super::plan::{Place, Plan, computed_columns};
use super::*;
use crate::analyzer::ColumnIdSet;
use crate::bigquery::post_resolver::partition_by::{PartitionBy, date_part, partition_by};
use crate::column_schema::PartitionKind;
use crate::types::DateTimestampPart;
use std::iter;

/// The parts by which the partitioning column may be truncated, the widest first.
const TRUNCATIONS: [DateTimestampPart; 10] = {
    use DateTimestampPart as P;
    [
        P::Year,
        P::Quarter,
        P::Month,
        P::Day,
        P::Hour,
        P::Minute,
        P::Second,
        P::Millisecond,
        P::Microsecond,
        P::Nanosecond,
    ]
};

const UNRELATED_COLUMN: &str = "Partitioning column of the incremental materialized view must either match partitioning \
     column or pseudo-column of the base table, or be a TIMESTAMP_TRUNC over it.";

pub(super) fn validate(
    view: &r::CreateMaterializedViewStmt,
    plan: &Plan<'_>,
    values: &mut OptionValueChecker<'_>,
) -> Result<()> {
    let output = |column: &r::ResolvedColumn| {
        let mut definitions = view.base.column_definition_list.iter();
        let at = definitions.position(|definition| definition.column.id == column.id)?;
        view.base.output_column_list.get(at)
    };
    if let [expr] = &*view.partition_by_list
        && let Some((column, by)) = partition_by(expr, |_, _| true)
        && let Some(output) = output(column)
    {
        partitioning(output, &by, plan, values)?;
    }
    for expr in &view.cluster_by_list {
        if let r::Expr::ColumnRef { column, .. } = expr
            && let Some(output) = output(column)
            && plan.is_aggregated(&output.column)
        {
            reject!(
                "Invalid clustering column '{}'. Incremental materialized views can not be \
                 clustered on an aggregated value.",
                output.name
            );
        }
    }
    Ok(())
}

fn partitioning<'a>(
    output: &r::OutputColumn,
    by: &PartitionBy<'_>,
    plan: &Plan<'a>,
    values: &mut OptionValueChecker<'_>,
) -> Result<()> {
    // The columns that the output is a copy of, with the parts that truncate them on the way.
    let origins =
        |place, column: &r::ResolvedColumn| plan.origins(place, &mut iter::once(column.id));
    let mut columns = vec![(origins(Place::default(), &output.column), &[][..])];
    let mut sources = Vec::new();
    for step in &plan.steps {
        let truncation = |columns: &[(ColumnIdSet, &'a [r::Expr])], column: &r::ResolvedColumn| {
            let column = plan.column(step.place, column.id);
            let read = columns
                .iter()
                .rfind(|(origins, _)| origins.contains(column));
            read.map(|(_, truncation)| *truncation)
        };
        if let r::Scan::Table(table) = step.scan {
            for (at, column) in table.column_list.iter().enumerate() {
                if let Some(truncation) = truncation(&columns, column)
                    && !plan.is_copy(plan.column(step.place, column.id))
                    && let Some(source) = table.catalog_column(at)
                {
                    sources.push((&table.table, &*source.name, truncation));
                }
            }
        }
        for computed in computed_columns(step.scan) {
            match truncation(&columns, &computed.column) {
                Some(truncation) if copied_column(&computed.expr).is_none() => {
                    let truncated = truncated_column(&computed.expr);
                    let Some((input, parts)) = truncated.filter(|_| truncation.is_empty()) else {
                        reject!("{UNRELATED_COLUMN}");
                    };
                    columns.push((origins(step.place, input), parts));
                }
                _ => {}
            }
        }
    }
    if sources.is_empty() {
        reject!("{UNRELATED_COLUMN}");
    }
    if plan
        .outer_joined_columns()
        .any(|column| (columns.iter()).any(|(origins, _)| origins.contains(column)))
    {
        reject!(
            "Incremental materialized view may not be partitioned by a field from the right side \
             of a left outer join"
        );
    }
    for (table, source, truncation) in sources {
        let Some(partitioning) = &table.partitioning else {
            reject!(
                "Partitioned incremental materialized view must be created on top of partitioned \
                 managed storage base table."
            );
        };
        let is_source = |column: &str| source.eq_ignore_case(column);
        let is_pseudo_column = is_source("_partitiontime") || is_source("_partitiondate");
        let (part, granularity) = match (by, partitioning) {
            (
                PartitionBy::Range(bounds),
                PartitionKind::IntegerRange {
                    column,
                    start,
                    end,
                    interval,
                },
            ) if is_source(column) => {
                let mut range = [0, 0, 1];
                for (bound, value) in bounds.iter().zip(&mut range) {
                    match values.constant(bound)?.as_deref() {
                        Some(r::Value::Int64(evaluated)) => *value = *evaluated,
                        _ => return Ok(()),
                    }
                }
                if range != [*start, *end, *interval] {
                    reject!(
                        "Range partitioning options (start, end, interval) must exactly match \
                         between incremental materialized view and the base table."
                    );
                }
                continue;
            }
            (
                PartitionBy::Time(part),
                PartitionKind::TimeColumn {
                    column,
                    granularity,
                },
            ) if is_source(column) => (part, granularity),
            (PartitionBy::Time(part), PartitionKind::IngestionTime { granularity })
                if is_pseudo_column =>
            {
                (part, granularity)
            }
            (PartitionBy::Time(_), PartitionKind::IntegerRange { .. })
            | (
                PartitionBy::Range(_),
                PartitionKind::TimeColumn { .. } | PartitionKind::IngestionTime { .. },
            ) => reject!(
                "Incremental materialized view and the base table must be either both time \
                 partitioned or range partitioned."
            ),
            _ => reject!("{UNRELATED_COLUMN}"),
        };
        if truncation.len() > 1 {
            reject!(
                "Incremental materialized view cannot be partitioned by TIMESTAMP_TRUNC with time \
                 zone specified."
            );
        }
        if part.name() != granularity.rest_name() {
            reject!(
                "Incremental materialized view and the base table must be partitioned with the \
                 same granularity."
            );
        }
        let Some(truncation) = truncation.first() else {
            continue;
        };
        if is_pseudo_column {
            reject!(
                "Materialized view cannot be partitioned by truncated _PARTITIONTIME because \
                 _PARTITIONTIME already has same granularity as partitioning interval."
            );
        }
        let mut finer = TRUNCATIONS.iter().skip_while(|wider| *wider != part);
        if !finer.any(|finer| date_part(truncation) == Some(*finer)) {
            reject!(
                "The DATE_TRUNC, DATETIME_TRUNC or TIMESTAMP_TRUNC expression used for the \
                 incremental materialized view's partitioning column needs to be more granular \
                 than the partitioning granularity and it can only be one of {}.",
                TRUNCATIONS.map(DateTimestampPart::name).join(", ")
            );
        }
    }
    Ok(())
}

/// The column that `expr` truncates, with the part and time zone by which it does.
fn truncated_column(expr: &r::Expr) -> Option<(&r::ResolvedColumn, &[r::Expr])> {
    use BuiltinFunction as B;
    match expr {
        r::Expr::FunctionCall {
            function: Function::Builtin(B::DateTrunc | B::DatetimeTrunc | B::TimestampTrunc),
            args,
            ..
        } => {
            let (input, parts) = args.split_first()?;
            Some((copied_column(input)?, parts))
        }
        _ => None,
    }
}
