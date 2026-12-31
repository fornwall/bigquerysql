use super::gap_fill::{interval_literal, interval_of_parts};
use super::*;
use crate::analyzer::value::{FoldEnv, fold_cast};
use crate::catalog::TableKind;
use crate::encoding::project::numbered_table;
use crate::encoding::{interval, temporal};
use crate::function::BuiltinFunction as F;
use crate::resolved::visit::{Node, Visitable};

pub(super) fn resolve(call: Call<'_>) -> Result<Vec<Column>> {
    let relation = call.relation();
    let input = &relation.schema;
    let is_table_clause = relation.scan.node_source() == Some(r::NodeSource::TableClause);
    let mut columns = match base_table(&relation.scan) {
        Some(scan) => {
            match scan.table.kind {
                TableKind::View | TableKind::MaterializedView | TableKind::Snapshot
                    if is_table_clause =>
                {
                    return Err(Error::invalid_value(format!(
                        "Change history are not supported on {}",
                        scan.table.full_name()
                    )));
                }
                TableKind::View | TableKind::MaterializedView => {
                    return Err(Error::unsupported(
                        "a history TVF over a read of a view, which BigQuery answers with an \
                         internal error",
                    ));
                }
                TableKind::External => {
                    return Err(Error::unsupported("change history of external tables"));
                }
                _ => {}
            }
            if scan.for_system_time_expr.is_some() {
                return Err(Error::unsupported(
                    "a history TVF over a table read FOR SYSTEM_TIME AS OF, which BigQuery \
                     answers with an internal error",
                ));
            }
            if is_table_clause {
                if scan.table.kind == TableKind::Wildcard {
                    return Err(Error::analysis(
                        AnalysisKind::CatalogFailure,
                        format!(
                            "Reading change history is not supported for wildcard table '{}'.",
                            scan.path
                        ),
                    ));
                }
                if call.name == "CHANGES" {
                    check_change_history(scan)?;
                }
            }
            let columns = scan.table.columns.iter();
            columns.filter(|c| !c.is_pseudo).cloned().collect()
        }
        None => input.clone(),
    };
    // CHANGES has this column only over a `TABLE` argument, and not over the table that a pipe
    // operator passes to it.
    if call.name == "CHANGES" && is_table_clause {
        columns.push(Column::new("_CHANGE_IS_FOR_UPDATE", Type::Bool));
    }
    columns.push(Column::new("_CHANGE_TYPE", Type::String));
    columns.push(Column::new("_CHANGE_TIMESTAMP", Type::Timestamp));
    Ok(columns)
}

fn base_table(scan: &r::Scan) -> Option<&r::TableScan> {
    match scan {
        r::Scan::Table(scan) if scan.table.kind != TableKind::InformationSchemaView => Some(scan),
        _ => None,
    }
}

fn check_change_history(scan: &r::TableScan) -> Result<()> {
    if scan.table.change_history_enabled {
        return Ok(());
    }
    let numbered = (scan.table.dataset.as_ref())
        .map(|dataset| numbered_table(&dataset.project, &dataset.dataset, &scan.table.name));
    let table = numbered.unwrap_or_else(|| scan.path.to_string());
    Err(Error::invalid_value(format!(
        "Change history is not enabled for table {table}. Please refer to \
             https://cloud.google.com/bigquery/docs/change-history#change_history_functions \
             for more details."
    )))
}

pub(super) fn check(call: Call<'_>, options: &AnalyzeOptions) -> Result<()> {
    if base_table(&call.relation().scan).is_none() {
        reject!("CDC streams are only supported over a base table");
    }
    let given = |index| call.expr(index).filter(|bound| !bound.is_null_literal());
    let (start, end) = (given(1), given(2));
    let known_end = end.map_or(Some((Origin::Statement, 0)), |end| timestamp(end, options));
    if let Some((start_origin, start)) = start.and_then(|start| timestamp(start, options))
        && let Some((end_origin, end)) = known_end
        && start_origin == end_origin
        && start >= end
    {
        reject!(
            "{} TVF requires that start timestamp value be less than end timestamp value",
            call.name
        );
    }
    for (name, bound) in [("start", start), ("end", end)] {
        for node in bound.into_iter().flat_map(Visitable::descendants) {
            if let Node::Expr(r::Expr::SubqueryExpr(subquery)) = node {
                reject!(
                    "EvaluateExpressionWithConstantArguments expects the expression to contain \
                     only functions, field accessors, struct/proto constructors, and constants. \
                     The actual expression of the {name} timestamp contains node {} subquery \
                     which is neither.",
                    subquery.subquery_type.label()
                );
            }
        }
    }
    Ok(())
}

/// What the microseconds of a timestamp that is known before execution count from.
#[derive(PartialEq)]
enum Origin {
    Epoch,
    Statement,
}

fn timestamp(mut expr: &r::Expr, options: &AnalyzeOptions) -> Option<(Origin, i64)> {
    let mut shifts = Vec::new();
    let literal = loop {
        if let Some(constant) = known_value(expr, options) {
            let r::Value::Timestamp(value) = *constant else {
                return None;
            };
            break Some(value);
        }
        let (function, args) = expr.as_builtin_call()?;
        let (source, width) = match (function, args) {
            (F::CurrentTimestamp, _) => break None,
            (F::Timestamp, [literal @ r::Expr::Literal { .. }]) => {
                let env = FoldEnv {
                    default_time_zone: &options.default_time_zone,
                    time_zone_offsets: options.time_zone_offsets.as_deref(),
                    undeclared: None,
                    sql: "",
                    struct_field_spans: None,
                };
                let Ok(r::Value::Timestamp(value)) = fold_cast(literal, &Type::Timestamp, env)
                else {
                    return None;
                };
                break Some(value);
            }
            (F::TimestampAdd | F::TimestampSub, [source, width @ ..]) => {
                (source, interval_of_parts(width))
            }
            (F::InternalAdd | F::InternalSubtract, [source, width])
                if *expr.ty() == Type::Timestamp =>
            {
                (source, interval_literal(width))
            }
            _ => return None,
        };
        let width = interval_micros(width?)?;
        shifts.push(match function {
            F::TimestampSub | F::InternalSubtract => -width,
            _ => width,
        });
        expr = source;
    };
    let (origin, mut micros, range) = match literal {
        Some(value) => (Origin::Epoch, value, temporal::MICROS),
        None => (Origin::Statement, 0, *temporal::MICROS.start()..=0),
    };
    for shift in shifts.into_iter().rev() {
        micros = micros.checked_add(shift).filter(|at| range.contains(at))?;
    }
    Some((origin, micros))
}

fn interval_micros(width: interval::Interval) -> Option<i64> {
    (width.months() == 0 && width.nanos() % 1000 == 0)
        .then(|| width.days() * temporal::MICROS_IN_DAY + (width.nanos() / 1000) as i64)
}
