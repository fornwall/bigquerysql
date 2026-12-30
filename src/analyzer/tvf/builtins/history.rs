use super::Arguments;
use super::gap_fill::{interval_literal, interval_of_parts};
use crate::AnalyzeOptions;
use crate::analyzer::value::{FoldEnv, fold_cast};
use crate::analyzer::{Analyzer, known_value};
use crate::catalog::{
    Column, TableKind, TableValuedFunctionArgument as Argument,
    TableValuedFunctionArgumentKind as Kind,
};
use crate::encoding::{interval, temporal};
use crate::error::{AnalysisKind, Error, Result};
use crate::function::{BuiltinFunction as F, Function};
use crate::resolved as r;
use crate::resolved::BuiltinTableValuedFunction as B;
use crate::resolved::visit::{Node, Visitable};
use crate::types::Type;

pub(super) fn declared() -> Vec<Argument> {
    vec![
        Argument::new(Kind::AnyRelation),
        Argument::positional(Type::Timestamp).optional(Some(r::Value::Null)),
        Argument::positional(Type::Timestamp).optional(Some(r::Value::Null)),
    ]
}

pub(super) fn resolve(
    analyzer: &Analyzer<'_>,
    function: B,
    call: Arguments<'_>,
) -> Result<Vec<Column>> {
    let relation = call.input();
    let input = &relation.schema;
    let is_table_clause = relation.scan.node_source() == Some(r::NodeSource::TableClause);
    let mut columns = match base_table(&relation.scan) {
        Some(scan) => {
            match scan.table.kind {
                TableKind::View | TableKind::MaterializedView | TableKind::Snapshot
                    if is_table_clause =>
                {
                    let name = analyzer.catalog.canonical_table_name(&*scan.table);
                    let name = name.unwrap_or_else(|| scan.path.to_string());
                    return Err(Error::analysis(
                        AnalysisKind::InvalidValue,
                        format!("Change history are not supported on {name}"),
                    ));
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
                if function == B::Changes {
                    check_change_history(analyzer, scan)?;
                }
            }
            let columns = scan.table.columns.iter();
            columns.filter(|c| !c.is_pseudo).cloned().collect()
        }
        None => input.clone(),
    };
    // CHANGES has this column only over a `TABLE` argument, and not over the table that a pipe
    // operator passes to it.
    if function == B::Changes && is_table_clause {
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

fn check_change_history(analyzer: &Analyzer<'_>, scan: &r::TableScan) -> Result<()> {
    if scan.table.change_history_enabled {
        return Ok(());
    }
    let numbered = analyzer.catalog.numbered_table_name(&*scan.table);
    let table = numbered.unwrap_or_else(|| scan.path.to_string());
    Err(Error::analysis(
        AnalysisKind::InvalidValue,
        format!(
            "Change history is not enabled for table {table}. Please refer to \
             https://cloud.google.com/bigquery/docs/change-history#change_history_functions \
             for more details."
        ),
    ))
}

pub(super) fn check(function: B, call: Arguments<'_>, options: &AnalyzeOptions) -> Result<()> {
    if base_table(&call.input().scan).is_none() {
        reject!("CDC streams are only supported over a base table");
    }
    let (Some(start), Some(end)) = (call.expr(1), call.expr(2)) else {
        unreachable!("the signature gives both timestamps a default")
    };
    let now = KnownTimestamp {
        is_relative: true,
        micros: 0,
    };
    let known_end = if end.is_null_literal() {
        Some(now)
    } else {
        timestamp(end, options)
    };
    if let (Some(start), Some(end)) = (timestamp(start, options), known_end)
        && start.is_relative == end.is_relative
        && start.micros >= end.micros
    {
        reject!(
            "{} TVF requires that start timestamp value be less than end timestamp value",
            function.name()
        );
    }
    for (name, bound) in [("start", start), ("end", end)] {
        let subquery = bound.descendants().find_map(|node| match node {
            Node::Expr(r::Expr::SubqueryExpr(subquery)) => Some(subquery.subquery_type.label()),
            _ => None,
        });
        if let Some(subquery) = subquery {
            reject!(
                "EvaluateExpressionWithConstantArguments expects the expression to contain only \
                 functions, field accessors, struct/proto constructors, and constants. The actual \
                 expression of the {name} timestamp contains node {subquery} subquery which is \
                 neither."
            );
        }
    }
    Ok(())
}

/// A timestamp whose value, or whose distance from the statement's start, is known before
/// execution.
struct KnownTimestamp {
    /// Whether `micros` counts from the statement's start instead of from the epoch.
    is_relative: bool,
    micros: i64,
}

fn timestamp(mut expr: &r::Expr, options: &AnalyzeOptions) -> Option<KnownTimestamp> {
    let mut shifts = Vec::new();
    let literal = loop {
        if let Some(constant) = known_value(expr, options) {
            let r::Value::Timestamp(value) = *constant else {
                return None;
            };
            break Some(value);
        }
        let r::Expr::FunctionCall {
            function: Function::Builtin(function),
            args,
            ..
        } = expr
        else {
            return None;
        };
        let (source, width) = match (function, &args[..]) {
            (F::CurrentTimestamp, _) => break None,
            (F::Timestamp, [literal @ r::Expr::Literal { .. }]) => {
                let zone = &options.default_time_zone;
                let env = FoldEnv::new(zone, options.time_zone_offsets.as_deref(), None, None);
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
    let range = match literal {
        Some(_) => temporal::MICROS,
        None => *temporal::MICROS.start()..=0,
    };
    let mut micros = literal.unwrap_or(0);
    for shift in shifts.into_iter().rev() {
        micros = micros.checked_add(shift).filter(|at| range.contains(at))?;
    }
    Some(KnownTimestamp {
        is_relative: literal.is_none(),
        micros,
    })
}

fn interval_micros(width: interval::Interval) -> Option<i64> {
    (width.months() == 0 && width.nanos() % 1000 == 0)
        .then(|| width.days() * temporal::MICROS_PER_DAY + (width.nanos() / 1000) as i64)
}
