use crate::ast;
use crate::catalog::{
    Column, TableKind, TableValuedFunctionArgument, TableValuedFunctionResult,
    TableValuedFunctionSignature,
};
use crate::encoding::{interval, temporal};
use crate::error::{Error, Result};
use crate::product::rejection_priority::RejectionPriority;
use crate::resolved as r;
use crate::resolved::visit::{Node, Visitable};
use crate::types::Type;
use crate::{BuiltinFunction as B, Function};

use super::super::super::Analyzer;

pub(super) fn signature() -> TableValuedFunctionSignature {
    TableValuedFunctionSignature {
        arguments: vec![
            TableValuedFunctionArgument::any_relation(),
            TableValuedFunctionArgument::positional(Type::Timestamp).optional(Some(r::Value::Null)),
            TableValuedFunctionArgument::positional(Type::Timestamp).optional(Some(r::Value::Null)),
        ],
        result: TableValuedFunctionResult::AnyRelation,
    }
}

enum Input<'a> {
    BaseTable(&'a r::TableScan),
    Wildcard(&'a r::TableScan),
    Derived,
}

pub(super) fn resolve(
    analyzer: &mut Analyzer<'_>,
    tvf: &ast::Tvf,
    arguments: &[r::TvfArgument],
    concrete: &[r::ConcreteTvfArgument],
    implicit_index: Option<usize>,
) -> Result<(Vec<Column>, r::HistoryBounds)> {
    let r::ConcreteTvfArgument::Relation(input) = &concrete[0] else {
        unreachable!("history TVF signatures begin with a relation")
    };
    let relation = arguments[0]
        .as_relation()
        .expect("a relation signature matched a relation argument");
    let written_as_table_clause = implicit_index.is_none()
        && matches!(
            tvf.args.first().map(|argument| &argument.value),
            Some(ast::TvfArgumentValue::Table(_))
        );
    let source = match &*relation.scan {
        r::Scan::Table(scan) => match scan.table.kind() {
            Some(TableKind::BaseTable | TableKind::Snapshot) => Input::BaseTable(scan),
            Some(TableKind::Wildcard) => Input::Wildcard(scan),
            Some(TableKind::View) if written_as_table_clause => {
                return Err(Error::unsupported(
                    "a history TVF whose TABLE argument names a view, which BigQuery refuses, \
                     in a stored body too, as `Change history are not supported on \
                     <project>:<dataset>.<view>`",
                ));
            }
            Some(TableKind::View) => {
                return Err(Error::unsupported(
                    "a history TVF over a read of a view, which BigQuery answers with an \
                     internal error",
                ));
            }
            Some(TableKind::InformationSchemaView) => Input::Derived,
            Some(TableKind::External) => {
                return Err(Error::unsupported("change history of external tables"));
            }
            None => {
                return Err(Error::unsupported(
                    "history TVF input table kind is unavailable from the catalog",
                ));
            }
        },
        _ => Input::Derived,
    };
    let evaluation = analyzer.history_timestamps;
    let algebrized = evaluation != r::HistoryBoundsEvaluation::Stored;
    let read = match source {
        Input::BaseTable(scan) | Input::Wildcard(scan) => Some(scan),
        Input::Derived => None,
    };
    if read.is_some_and(|scan| scan.for_system_time_expr.is_some()) {
        return Err(Error::unsupported(
            "a history TVF over a table read FOR SYSTEM_TIME AS OF, which BigQuery answers \
             with an internal error",
        ));
    }
    match source {
        Input::Wildcard(scan) if written_as_table_clause => {
            return Err(Error::catalog_failure(
                None,
                format!(
                    "Reading change history is not supported for wildcard table '{}'.",
                    scan.written_path
                ),
            ));
        }
        Input::BaseTable(scan)
            if written_as_table_clause
                && tvf.name.names[0].name.eq_ignore_ascii_case("CHANGES") =>
        {
            match scan.table.change_history_enabled() {
                Some(true) => {}
                Some(false) => {
                    let table = analyzer
                        .catalog
                        .numbered_table_name(&*scan.table)
                        .unwrap_or_else(|| scan.written_path.to_string());
                    return Err(Error::catalog_failure(
                        None,
                        format!(
                            "Change history is not enabled for table {table}. Please refer to \
                             https://cloud.google.com/bigquery/docs/change-history#change_history_functions \
                             for more details."
                        ),
                    ));
                }
                None => {
                    return Err(Error::unsupported(
                        "CHANGES requires the catalog's change-history setting",
                    ));
                }
            }
        }
        _ => {}
    }
    let history_input = match source {
        Input::BaseTable(_) if written_as_table_clause => r::HistoryInput::TableArgument,
        Input::BaseTable(_) | Input::Wildcard(_) => r::HistoryInput::TableRead,
        Input::Derived => r::HistoryInput::NotABaseTable,
    };
    match (read, algebrized) {
        (Some(_), true) => check_timestamps(analyzer, tvf, arguments, implicit_index),
        (Some(_), false) => {}
        (None, true) => analyzer.collected_rejections.note(
            RejectionPriority::BuiltinTvf,
            "CDC streams are only supported over a base table",
        ),
        (None, false) => {}
    }
    let mut columns = read.map_or_else(
        || input.clone(),
        |scan| {
            scan.table
                .columns()
                .iter()
                .filter(|column| !column.is_pseudo_column())
                .cloned()
                .collect()
        },
    );
    columns.push(Column::new("_CHANGE_TYPE", Type::String));
    columns.push(Column::new("_CHANGE_TIMESTAMP", Type::Timestamp));
    Ok((
        columns,
        r::HistoryBounds {
            input: history_input,
            evaluation,
        },
    ))
}

fn check_timestamps(
    analyzer: &mut Analyzer<'_>,
    tvf: &ast::Tvf,
    arguments: &[r::TvfArgument],
    implicit_index: Option<usize>,
) {
    let start = arguments.get(1).and_then(r::TvfArgument::as_expr);
    let end = arguments.get(2).and_then(r::TvfArgument::as_expr);
    let ordered = start.zip(end).and_then(|(start, end)| {
        let start = timestamp(start, analyzer)?;
        let end = if end.is_null_literal() {
            Some(TimestampValue::StatementTime { shift: 0 })
        } else {
            timestamp(end, analyzer)
        }?;
        match (start, end) {
            (TimestampValue::Literal(start), TimestampValue::Literal(end)) => Some(start < end),
            (
                TimestampValue::StatementTime { shift: start },
                TimestampValue::StatementTime { shift: end },
            ) => Some(start < end),
            _ => None,
        }
    });
    if ordered == Some(false) {
        analyzer.collected_rejections.note(
            RejectionPriority::BuiltinTvf,
            format!(
                "{} TVF requires that start timestamp value be less than end timestamp value",
                tvf.name.names[0].name.to_ascii_uppercase()
            ),
        );
    } else if let Some((slot, subquery)) = [start, end]
        .into_iter()
        .zip(1..)
        .find_map(|(expr, slot)| Some((slot, first_subquery(expr?)?)))
    {
        match analyzer.history_timestamps {
            r::HistoryBoundsEvaluation::Stored => {
                unreachable!("a stored body's history call is never checked for its timestamps")
            }
            r::HistoryBoundsEvaluation::AtStatementTime => {
                let written = written_timestamp(tvf, slot, implicit_index)
                    .span()
                    .text(analyzer.src);
                analyzer.collected_rejections.note(
                    RejectionPriority::BuiltinTvf,
                    format!(
                        "EvaluateExpressionWithConstantArguments expects the expression to \
                         contain only functions, field accessors, struct/proto \
                         constructors, and constants. The actual expression {written} \
                         contains node {} subquery which is neither.",
                        subquery.subquery_type.label()
                    ),
                );
            }
            r::HistoryBoundsEvaluation::Unmeasured => analyzer.collected_rejections.note_error(
                RejectionPriority::BuiltinTvf,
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

fn written_timestamp(tvf: &ast::Tvf, slot: usize, implicit_index: Option<usize>) -> &ast::Expr {
    let written_at = slot - usize::from(implicit_index.is_some_and(|implicit| implicit < slot));
    match tvf.args.get(written_at).map(|argument| &argument.value) {
        Some(ast::TvfArgumentValue::Expr(expr)) => expr,
        written => unreachable!(
            "a history timestamp slot resolved to a subquery-bearing expression, so its \
             positional argument was written as an expression, not {written:?}"
        ),
    }
}

enum TimestampValue {
    Literal(i128),
    StatementTime { shift: i128 },
}

fn timestamp(mut expr: &r::Expr, analyzer: &Analyzer<'_>) -> Option<TimestampValue> {
    let mut shifts = Vec::new();
    let value = loop {
        match expr {
            r::Expr::Literal {
                value: r::Value::Timestamp(value),
                ..
            } => break *value,
            r::Expr::Constant { constant, .. } => {
                let r::Value::Timestamp(value) = constant.value()? else {
                    return None;
                };
                break *value;
            }
            r::Expr::FunctionCall {
                function: Function::Builtin(B::CurrentTimestamp),
                ..
            } => return statement_time_shift(shifts),
            r::Expr::FunctionCall {
                function: Function::Builtin(B::Timestamp),
                args,
                ..
            } if args.len() == 1 && matches!(args[0], r::Expr::Literal { .. }) => {
                let crate::analyzer::value::Folded::To(r::Value::Timestamp(value)) =
                    crate::analyzer::value::fold_cast(
                        &args[0],
                        &Type::Timestamp,
                        analyzer.fold_env(),
                    )
                else {
                    return None;
                };
                break value;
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
                let width = interval_picos(width)?;
                shifts.push(if *function == B::TimestampSub {
                    -width
                } else {
                    width
                });
                expr = source;
            }
            r::Expr::FunctionCall {
                function: Function::Builtin(function @ (B::InternalAdd | B::InternalSubtract)),
                args,
                ..
            } if *expr.ty() == Type::Timestamp => {
                let [source, width] = args.as_slice() else {
                    return None;
                };
                let width = interval_picos(super::gap_fill::interval_literal(width)?)?;
                shifts.push(if *function == B::InternalSubtract {
                    -width
                } else {
                    width
                });
                expr = source;
            }
            _ => return None,
        }
    };
    let mut value = value;
    for shift in shifts.into_iter().rev() {
        value = value.checked_add(shift)?;
        if !temporal::TIMESTAMP_PICOS.contains(&value) {
            return None;
        }
    }
    Some(TimestampValue::Literal(value))
}

fn statement_time_shift(shifts: Vec<i128>) -> Option<TimestampValue> {
    let earliest = *temporal::TIMESTAMP_PICOS.start();
    let mut shift: i128 = 0;
    for width in shifts.into_iter().rev() {
        shift = shift.checked_add(width)?;
        if !(earliest..=0).contains(&shift) {
            return None;
        }
    }
    Some(TimestampValue::StatementTime { shift })
}

fn interval_picos(width: interval::Interval) -> Option<i128> {
    (width.months == 0 && width.nanos % 1000 == 0)
        .then(|| i128::from(width.days) * 86_400 * temporal::PICOS_PER_SECOND + width.nanos * 1000)
}
