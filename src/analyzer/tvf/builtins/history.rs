use super::BuiltinCall;
use super::gap_fill::interval_literal;
use crate::analyzer::Analyzer;
use crate::analyzer::value::{Folded, fold_cast};
use crate::ast;
use crate::bigquery::deferred_errors::ErrorPriority;
use crate::catalog::{
    Column, TableKind, TableValuedFunctionArgument as Argument, TableValuedFunctionResult,
    TableValuedFunctionSignature,
};
use crate::encoding::{interval, temporal};
use crate::error::{Error, Result};
use crate::function::{BuiltinFunction as B, Function};
use crate::resolved as r;
use crate::resolved::BuiltinTableValuedFunction;
use crate::resolved::visit::{Node, Visitable};
use crate::types::Type;

pub(super) fn signature() -> TableValuedFunctionSignature {
    TableValuedFunctionSignature {
        arguments: vec![
            Argument::any_relation(),
            Argument::positional(Type::Timestamp).optional(Some(r::Value::Null)),
            Argument::positional(Type::Timestamp).optional(Some(r::Value::Null)),
        ],
        result: TableValuedFunctionResult::AnyRelation,
    }
}

pub(super) fn resolve(
    analyzer: &mut Analyzer<'_>,
    call: &BuiltinCall<'_>,
) -> Result<(Vec<Column>, r::HistoryBounds)> {
    let (relation, input) = call.input();
    let is_table_clause = call.bound.implicit_index.is_none()
        && matches!(call.tvf.args[0].value, ast::TvfArgumentValue::Table(_));
    let table = match &*relation.scan {
        r::Scan::Table(scan) => match scan.table.kind() {
            Some(TableKind::BaseTable | TableKind::Snapshot | TableKind::Wildcard) => Some(scan),
            Some(TableKind::InformationSchemaView) => None,
            Some(TableKind::View) => {
                return Err(Error::unsupported(if is_table_clause {
                    "a history TVF whose TABLE argument names a view, which BigQuery rejects, \
                     in a stored body too, as `Change history are not supported on \
                     <project>:<dataset>.<view>`"
                } else {
                    "a history TVF over a read of a view, which BigQuery answers with an \
                     internal error"
                }));
            }
            Some(TableKind::External) => {
                return Err(Error::unsupported("change history of external tables"));
            }
            None => {
                return Err(Error::unsupported(
                    "history TVF input table kind is unavailable from the catalog",
                ));
            }
        },
        _ => None,
    };
    if table.is_some_and(|scan| scan.for_system_time_expr.is_some()) {
        return Err(Error::unsupported(
            "a history TVF over a table read FOR SYSTEM_TIME AS OF, which BigQuery answers \
             with an internal error",
        ));
    }
    if let Some(scan) = table
        && is_table_clause
    {
        if scan.table.kind() == Some(TableKind::Wildcard) {
            return Err(Error::catalog_failure(
                None,
                format!(
                    "Reading change history is not supported for wildcard table '{}'.",
                    scan.written_path
                ),
            ));
        }
        if call.builtin == BuiltinTableValuedFunction::Changes {
            check_change_history(analyzer, scan)?;
        }
    }
    let evaluation = analyzer.history_timestamps;
    if evaluation != r::HistoryBoundsEvaluation::Stored {
        if table.is_some() {
            check_timestamps(analyzer, call);
        } else {
            analyzer.deferred_errors.defer(
                ErrorPriority::BuiltinTvf,
                "CDC streams are only supported over a base table",
            );
        }
    }
    let mut columns: Vec<Column> = match table {
        Some(scan) => scan
            .table
            .columns()
            .iter()
            .filter(|column| !column.is_pseudo_column())
            .cloned()
            .collect(),
        None => input.to_vec(),
    };
    columns.push(Column::new("_CHANGE_TYPE", Type::String));
    columns.push(Column::new("_CHANGE_TIMESTAMP", Type::Timestamp));
    let input = match table {
        None => r::HistoryInput::NotABaseTable,
        Some(_) if is_table_clause => r::HistoryInput::TableArgument,
        Some(_) => r::HistoryInput::TableRead,
    };
    Ok((columns, r::HistoryBounds { input, evaluation }))
}

fn check_change_history(analyzer: &Analyzer<'_>, scan: &r::TableScan) -> Result<()> {
    match scan.table.change_history_enabled() {
        Some(true) => Ok(()),
        Some(false) => {
            let table = analyzer
                .catalog
                .numbered_table_name(&*scan.table)
                .unwrap_or_else(|| scan.written_path.to_string());
            Err(Error::catalog_failure(
                None,
                format!(
                    "Change history is not enabled for table {table}. Please refer to \
                     https://cloud.google.com/bigquery/docs/change-history#change_history_functions \
                     for more details."
                ),
            ))
        }
        None => Err(Error::unsupported(
            "CHANGES requires the catalog's change-history setting",
        )),
    }
}

fn check_timestamps(analyzer: &mut Analyzer<'_>, call: &BuiltinCall<'_>) {
    let bounds = [call.expr(1), call.expr(2)];
    let ordered = bounds[0].zip(bounds[1]).and_then(|(start, end)| {
        let start = timestamp(start, analyzer)?;
        let end = if end.is_null_literal() {
            KnownTimestamp {
                is_relative: true,
                picos: 0,
            }
        } else {
            timestamp(end, analyzer)?
        };
        (start.is_relative == end.is_relative).then_some(start.picos < end.picos)
    });
    if ordered == Some(false) {
        analyzer.deferred_errors.defer(
            ErrorPriority::BuiltinTvf,
            format!(
                "{} TVF requires that start timestamp value be less than end timestamp value",
                call.builtin.name()
            ),
        );
    } else if let Some((slot, subquery)) = bounds
        .into_iter()
        .zip(1..)
        .find_map(|(expr, slot)| Some((slot, first_subquery(expr?)?)))
    {
        match analyzer.history_timestamps {
            r::HistoryBoundsEvaluation::Stored => {
                unreachable!("a stored body's history call is never checked for its timestamps")
            }
            r::HistoryBoundsEvaluation::AtStatementTime => {
                let source = source_argument(call, slot).span().text(analyzer.src);
                analyzer.deferred_errors.defer(
                    ErrorPriority::BuiltinTvf,
                    format!(
                        "EvaluateExpressionWithConstantArguments expects the expression to \
                         contain only functions, field accessors, struct/proto \
                         constructors, and constants. The actual expression {source} \
                         contains node {} subquery which is neither.",
                        subquery.subquery_type.label()
                    ),
                );
            }
            r::HistoryBoundsEvaluation::Unmeasured => analyzer.deferred_errors.defer_error(
                ErrorPriority::BuiltinTvf,
                Error::unsupported("history TVF timestamp evaluation of a subquery expression"),
            ),
        }
    }
}

fn first_subquery(expr: &r::Expr) -> Option<&r::SubqueryExpr> {
    expr.descendants().find_map(|node| match node {
        Node::Expr(r::Expr::SubqueryExpr(subquery)) => Some(&**subquery),
        _ => None,
    })
}

fn source_argument<'a>(call: &BuiltinCall<'a>, slot: usize) -> &'a ast::Expr {
    let index = slot - usize::from(call.bound.implicit_index.is_some_and(|index| index < slot));
    match call.tvf.args.get(index).map(|argument| &argument.value) {
        Some(ast::TvfArgumentValue::Expr(expr)) => expr,
        _ => unreachable!("argument {index}, a timestamp with a subquery, is an expression"),
    }
}

/// A timestamp whose value, or whose distance from the statement's start, is known before
/// execution.
struct KnownTimestamp {
    /// Whether `picos` counts from the statement's start instead of from the epoch.
    is_relative: bool,
    picos: i128,
}

fn timestamp(mut expr: &r::Expr, analyzer: &Analyzer<'_>) -> Option<KnownTimestamp> {
    let mut shifts = Vec::new();
    let literal = loop {
        let (source, width, subtracts) = match expr {
            r::Expr::Literal {
                value: r::Value::Timestamp(value),
                ..
            } => break Some(*value),
            r::Expr::Constant { constant, .. } => {
                let r::Value::Timestamp(value) = constant.value()? else {
                    return None;
                };
                break Some(*value);
            }
            r::Expr::FunctionCall {
                function: Function::Builtin(B::CurrentTimestamp),
                ..
            } => break None,
            r::Expr::FunctionCall {
                function: Function::Builtin(B::Timestamp),
                args,
                ..
            } if args.len() == 1 && matches!(args[0], r::Expr::Literal { .. }) => {
                let Folded::To(r::Value::Timestamp(value)) =
                    fold_cast(&args[0], &Type::Timestamp, analyzer.fold_env())
                else {
                    return None;
                };
                break Some(value);
            }
            r::Expr::FunctionCall {
                function: Function::Builtin(function @ (B::TimestampAdd | B::TimestampSub)),
                args,
                ..
            } => {
                let [
                    source,
                    r::Expr::Literal {
                        value: r::Value::Int64(count),
                        ..
                    },
                    r::Expr::Literal {
                        value: r::Value::DatePart(part),
                        ..
                    },
                ] = args.as_slice()
                else {
                    return None;
                };
                let width = interval::from_integer(*count, *part).ok()?;
                (source, width, *function == B::TimestampSub)
            }
            r::Expr::FunctionCall {
                function: Function::Builtin(function @ (B::InternalAdd | B::InternalSubtract)),
                args,
                ..
            } if *expr.ty() == Type::Timestamp => {
                let [source, width] = args.as_slice() else {
                    return None;
                };
                let width = interval_literal(width)?;
                (source, width, *function == B::InternalSubtract)
            }
            _ => return None,
        };
        let width = interval_picos(width)?;
        shifts.push(if subtracts { -width } else { width });
        expr = source;
    };
    let range = match literal {
        Some(_) => temporal::TIMESTAMP_PICOS,
        None => *temporal::TIMESTAMP_PICOS.start()..=0,
    };
    let picos = shifts
        .into_iter()
        .rev()
        .try_fold(literal.unwrap_or(0), |picos: i128, shift| {
            picos
                .checked_add(shift)
                .filter(|picos| range.contains(picos))
        })?;
    Some(KnownTimestamp {
        is_relative: literal.is_none(),
        picos,
    })
}

fn interval_picos(width: interval::Interval) -> Option<i128> {
    (width.months == 0 && width.nanos % 1000 == 0)
        .then(|| i128::from(width.days) * 86_400 * temporal::PICOS_PER_SECOND + width.nanos * 1000)
}
