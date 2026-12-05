use bigquerysql::ast::{Expr, PathExpression, visit::Node};

use crate::analyzer::applicability::line_and_column;
use crate::analyzer::corpus::{Case, Mode, split_position};
use crate::analyzer::outcome::{Evaluation, RESOLVED_SUCCESSFULLY};
use crate::feature::LanguageFeature;

pub(super) fn recorded_missing_builtin_with_disabled_feature(
    case: &Case,
    evaluation: &Evaluation,
) -> Option<String> {
    if evaluation.actual != RESOLVED_SUCCESSFULLY {
        return None;
    }
    let (name, feature, _) = recorded_missing_builtin_call(case, evaluation)?;
    Some(format!(
        "the case left FEATURE_{} off, which removes the builtin {name} from upstream's \
         catalog (builtin_function_internal_2.cc), but BigQuery registers it; dry runs \
         against bigquerytest-503519 on 2026-11-03 accepted every affected civiltime \
         input that resolves here, including all three bucket functions and LAST_DAY; \
         only successful analysis at the recorded builtin call is substituted",
        feature.upstream_name(),
    ))
}

pub(super) fn recorded_missing_builtin_answered_with_its_date_part_refusal(
    case: &Case,
    evaluation: &Evaluation,
) -> Option<String> {
    let (ours, ours_position) = split_position(&evaluation.actual);
    let (_, recorded_position) = split_position(&evaluation.expected);
    if ours_position.is_none() || ours_position != recorded_position {
        return None;
    }
    let (name, feature, written_part) = recorded_missing_builtin_call(case, evaluation)?;
    let refusal = date_part_refusal(ours.strip_prefix("ERROR: ")?)?;
    let refuses_the_written_part = matches!(
        refusal,
        DatePartRefusal::Part { function, part, .. }
            if function == name.to_ascii_uppercase() && Some(part) == written_part.as_deref()
    );
    (refuses_the_written_part && refusal.is_measured()).then(|| {
        format!(
            "the case left FEATURE_{} off, which removes the builtin {name} from upstream's \
             catalog, but BigQuery registers it and refuses the date part written at this call \
             in the sentence we answered, at the call: dry runs against bigquerytest-503519 on \
             2026-11-07 answered every such civiltime.test input byte for byte, for example \
             `select last_day(date '2020-07-10', SECOND)` with `LAST_DAY does not support the \
             SECOND date part at [1:8]`; only those measured refusals are substituted",
            feature.upstream_name(),
        )
    })
}

pub(super) fn recorded_gate_error_answered_with_a_date_part_refusal(
    case: &Case,
    evaluation: &Evaluation,
) -> Option<String> {
    let (recorded, recorded_position) = split_position(&evaluation.expected);
    let (ours, ours_position) = split_position(&evaluation.actual);
    let recorded = recorded.strip_prefix("ERROR: ")?;
    let feature = [LanguageFeature::CivilTime, LanguageFeature::WeekWithWeekday]
        .into_iter()
        .find(|feature| {
            feature.enabled()
                && !case.config.features.contains(feature)
                && feature.info().analyzer_gate_errors.contains(&recorded)
        })?;
    let ours_at = line_and_column(ours_position.as_deref())?;
    let gate_at = line_and_column(recorded_position.as_deref())?;
    let refusal = date_part_refusal(ours.strip_prefix("ERROR: ")?)?;
    let statement = bigquerysql::parse(&case.sql).ok()?;
    let at = |offset: usize| {
        let position = bigquerysql::Position::in_source(&case.sql, offset);
        (position.line, position.column)
    };
    let expected = Node::Statement(&statement)
        .descendants()
        .filter_map(Node::as_expr)
        .filter(|expr| {
            let span = expr.span();
            at(span.start) == ours_at && at(span.start) <= gate_at && gate_at < at(span.end)
        })
        .find_map(
            |call| match (call, recorded.strip_prefix("Type not found: ")) {
                (
                    Expr::Extract {
                        part, time_zone, ..
                    },
                    Some(ty),
                ) => {
                    let function = format!("EXTRACT from {}", ty.to_ascii_uppercase());
                    Some(match time_zone {
                        Some(_) => ExpectedRefusal::TimeZone { function },
                        None => ExpectedRefusal::Part {
                            function,
                            part: written_date_part(part)?,
                        },
                    })
                }
                (
                    Expr::FunctionCall {
                        name,
                        chained_base: None,
                        args,
                        ..
                    },
                    None,
                ) => Some(ExpectedRefusal::Part {
                    function: single_name(name)?,
                    part: written_date_part(args.last()?)?,
                }),
                _ => None,
            },
        )?;
    (expected.is(&refusal) && refusal.is_measured()).then(|| {
        format!(
            "the case left FEATURE_{} off, which BigQuery has on, so the recorded gate error is \
             never the service's; it refuses the date part written at the call that contains \
             the gate, in the sentence we answered: dry runs against bigquerytest-503519 on \
             2026-11-07 answered every such civiltime.test input byte for byte, for example \
             `select extract(YEAR from time '12:34:56');` with `EXTRACT from TIME does not \
             support the YEAR date part at [1:8]`, and each TIME_TRUNC over week(<weekday>) \
             with `TIME_TRUNC does not support the WEEK(<WEEKDAY>) date part`, or the WEEK \
             date part for SUNDAY; only those measured refusals are substituted",
            feature.upstream_name(),
        )
    })
}

const MEASURED_DATE_PART_REFUSALS: &[(&str, Option<&str>, &[&str])] = &[
    ("TIME_ADD", None, TIME_ARITHMETIC_PARTS),
    ("TIME_SUB", None, TIME_ARITHMETIC_PARTS),
    (
        "TIME_DIFF",
        Some("TIME"),
        &[
            "DATE",
            "DATETIME",
            "DAY",
            "DAYOFWEEK",
            "DAYOFYEAR",
            "ISOWEEK",
            "ISOYEAR",
            "MONTH",
            "NANOSECOND",
            "QUARTER",
            "TIME",
            "WEEK",
            "YEAR",
        ],
    ),
    (
        "TIME_TRUNC",
        None,
        &[
            "DATE",
            "DATETIME",
            "DAY",
            "DAYOFWEEK",
            "DAYOFYEAR",
            "ISOWEEK",
            "ISOYEAR",
            "MONTH",
            "NANOSECOND",
            "QUARTER",
            "TIME",
            "WEEK",
            "WEEK(MONDAY)",
            "WEEK(TUESDAY)",
            "WEEK(WEDNESDAY)",
            "WEEK(THURSDAY)",
            "WEEK(FRIDAY)",
            "WEEK(SATURDAY)",
            "YEAR",
        ],
    ),
    ("DATETIME_ADD", Some("DATETIME"), DATETIME_ARITHMETIC_PARTS),
    ("DATETIME_SUB", Some("DATETIME"), DATETIME_ARITHMETIC_PARTS),
    (
        "DATETIME_DIFF",
        Some("DATETIME"),
        &[
            "DATE",
            "DATETIME",
            "DAYOFWEEK",
            "DAYOFYEAR",
            "NANOSECOND",
            "TIME",
        ],
    ),
    (
        "DATETIME_TRUNC",
        None,
        &[
            "DATE",
            "DATETIME",
            "DAYOFWEEK",
            "DAYOFYEAR",
            "NANOSECOND",
            "TIME",
        ],
    ),
    ("LAST_DAY", None, &["SECOND"]),
    (
        "EXTRACT from TIME",
        None,
        &[
            "DATE",
            "DATETIME",
            "DAY",
            "DAYOFWEEK",
            "DAYOFYEAR",
            "ISOWEEK",
            "ISOYEAR",
            "MONTH",
            "QUARTER",
            "TIME",
            "WEEK",
            "YEAR",
        ],
    ),
    ("EXTRACT from DATETIME", None, &["DATETIME"]),
];

const TIME_ARITHMETIC_PARTS: &[&str] = &[
    "DATE",
    "DAY",
    "DAYOFWEEK",
    "DAYOFYEAR",
    "ISOWEEK",
    "ISOYEAR",
    "MONTH",
    "NANOSECOND",
    "QUARTER",
    "TIME",
    "WEEK",
    "YEAR",
];

const DATETIME_ARITHMETIC_PARTS: &[&str] = &[
    "DATE",
    "DAYOFWEEK",
    "DAYOFYEAR",
    "ISOWEEK",
    "ISOYEAR",
    "NANOSECOND",
    "TIME",
];

const MEASURED_TIME_ZONE_REFUSALS: [&str; 2] = ["EXTRACT from TIME", "EXTRACT from DATETIME"];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DatePartRefusal<'a> {
    Part {
        function: &'a str,
        part: &'a str,
        operand: Option<&'a str>,
    },
    TimeZone {
        function: &'a str,
    },
}

impl DatePartRefusal<'_> {
    fn is_measured(self) -> bool {
        match self {
            DatePartRefusal::Part {
                function,
                part,
                operand,
            } => MEASURED_DATE_PART_REFUSALS
                .iter()
                .any(|(refusing, named, parts)| {
                    *refusing == function && *named == operand && parts.contains(&part)
                }),
            DatePartRefusal::TimeZone { function } => {
                MEASURED_TIME_ZONE_REFUSALS.contains(&function)
            }
        }
    }
}

enum ExpectedRefusal {
    Part { function: String, part: String },
    TimeZone { function: String },
}

impl ExpectedRefusal {
    fn is(&self, refusal: &DatePartRefusal<'_>) -> bool {
        match (self, refusal) {
            (
                ExpectedRefusal::Part { function, part },
                DatePartRefusal::Part {
                    function: refusing,
                    part: refused,
                    ..
                },
            ) => function == refusing && part == refused,
            (
                ExpectedRefusal::TimeZone { function },
                DatePartRefusal::TimeZone { function: refusing },
            ) => function == refusing,
            _ => false,
        }
    }
}

fn date_part_refusal(sentence: &str) -> Option<DatePartRefusal<'_>> {
    let (function, refused) = sentence.split_once(" does not support ")?;
    if refused == "AT TIME ZONE" {
        return Some(DatePartRefusal::TimeZone { function });
    }
    let (part, tail) = refused.strip_prefix("the ")?.split_once(" date part")?;
    let operand = match tail {
        "" => None,
        tail => Some(
            tail.strip_prefix(" when the argument is ")?
                .strip_suffix(" type")?,
        ),
    };
    Some(DatePartRefusal::Part {
        function,
        part,
        operand,
    })
}

fn single_name(path: &PathExpression) -> Option<String> {
    match path.names.as_slice() {
        [identifier] => Some(identifier.name.to_ascii_uppercase()),
        _ => None,
    }
}

fn written_date_part(expr: &Expr) -> Option<String> {
    match expr {
        Expr::IntervalExpr {
            part,
            part_to: None,
            ..
        } => Some(part.name.to_ascii_uppercase()),
        Expr::Path(path) => single_name(path),
        Expr::FunctionCall {
            name,
            chained_base: None,
            args,
            ..
        } => {
            let [Expr::Path(weekday)] = args.as_slice() else {
                return None;
            };
            let (part, weekday) = (single_name(name)?, single_name(weekday)?);
            match (part.as_str(), weekday.as_str()) {
                ("WEEK", "SUNDAY") => Some(part),
                ("WEEK", _) => Some(format!("{part}({weekday})")),
                _ => None,
            }
        }
        _ => None,
    }
}

fn recorded_missing_builtin_call(
    case: &Case,
    evaluation: &Evaluation,
) -> Option<(String, LanguageFeature, Option<String>)> {
    if case.mode != Mode::Statement {
        return None;
    }
    let (recorded, position) = split_position(&evaluation.expected);
    let recorded = recorded.strip_prefix("ERROR: Function not found: ")?;
    let name = recorded
        .split_once("; Did you mean ")
        .map_or(recorded, |(name, _)| name)
        .trim_matches('`');
    let required: &[LanguageFeature] = match name.to_ascii_lowercase().as_str() {
        "current_time" | "current_datetime" | "time" | "datetime" | "time_add" | "time_sub"
        | "time_diff" | "time_trunc" | "datetime_add" | "datetime_sub" | "datetime_diff"
        | "datetime_trunc" | "format_time" | "format_datetime" | "parse_time"
        | "parse_datetime" => &[LanguageFeature::CivilTime],
        "date_bucket" | "timestamp_bucket" => &[
            LanguageFeature::TimeBucketFunctions,
            LanguageFeature::IntervalType,
        ],
        "datetime_bucket" => &[
            LanguageFeature::TimeBucketFunctions,
            LanguageFeature::IntervalType,
            LanguageFeature::CivilTime,
        ],
        "last_day" => &[
            LanguageFeature::AdditionalStringFunctions,
            LanguageFeature::CivilTime,
        ],
        _ => return None,
    };
    let feature = required
        .iter()
        .find(|feature| feature.enabled() && !case.config.features.contains(feature))?;
    let position = position?;
    let statement = bigquerysql::parse(&case.sql).ok()?;
    let written_part = Node::Statement(&statement)
        .descendants()
        .filter_map(Node::as_expr)
        .find_map(|expr| {
            let (path, args) = match expr {
                Expr::FunctionCall {
                    name,
                    chained_base: None,
                    args,
                    ..
                } => (name, args.as_slice()),
                Expr::Path(path)
                    if name.eq_ignore_ascii_case("current_time")
                        || name.eq_ignore_ascii_case("current_datetime") =>
                {
                    (path, &[][..])
                }
                _ => return None,
            };
            let [identifier] = path.names.as_slice() else {
                return None;
            };
            let at = bigquerysql::Position::in_source(&case.sql, path.span.start);
            (identifier.name.eq_ignore_ascii_case(name)
                && position == format!("{}:{}", at.line, at.column))
            .then(|| args.last().and_then(written_date_part))
        })?;
    Some((name.to_string(), *feature, written_part))
}

pub(super) fn recorded_date_part_error_without_extended_signature(
    case: &Case,
    evaluation: &Evaluation,
) -> Option<String> {
    if case
        .config
        .features
        .contains(&LanguageFeature::ExtendedDateTimeSignatures)
    {
        return None;
    }
    let (recorded, recorded_position) = split_position(&evaluation.expected);
    let (actual, actual_position) = split_position(&evaluation.actual);
    if recorded_position.is_none() || actual_position != recorded_position {
        return None;
    }
    let (function, part) = recorded
        .strip_prefix("ERROR: ")?
        .split_once(" does not support the ")?;
    if !matches!(
        function,
        "DATE_ADD"
            | "DATE_SUB"
            | "DATETIME_ADD"
            | "DATETIME_SUB"
            | "TIMESTAMP_ADD"
            | "TIMESTAMP_SUB"
            | "DATE_DIFF"
            | "DATETIME_DIFF"
            | "TIME_DIFF"
            | "TIMESTAMP_DIFF"
    ) || !part.ends_with(" date part")
    {
        return None;
    }
    let ty = actual
        .strip_prefix(&recorded)?
        .strip_prefix(" when the argument is ")?
        .strip_suffix(" type")?;
    matches!(ty, "DATE" | "DATETIME" | "TIME" | "TIMESTAMP").then(|| {
        "the case left FEATURE_EXTENDED_DATE_TIME_SIGNATURES off, which omits the operand \
         type from upstream's date arithmetic diagnostic (builtin_function_internal_1.cc); \
         BigQuery includes it, verified against bigquerytest-503519 on 2026-11-03; the \
         function, unsupported date part and error position still match exactly"
            .to_string()
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::analyzer::corpus::{Config, Expected};

    fn case(sql: &str) -> Case {
        Case {
            file: "civiltime.test".to_string(),
            sql: sql.to_string(),
            substitution: None,
            occurrence: 1,
            mode: Mode::Statement,
            config: Config {
                features: Default::default(),
                ..Config::default()
            },
            expected: None,
            recorded_group: true,
        }
    }

    fn evaluation(recorded: &str, actual: &str) -> Evaluation {
        Evaluation {
            reason: None,
            expected: recorded.to_string(),
            actual: actual.to_string(),
        }
    }

    #[test]
    fn a_missing_temporal_builtin_needs_its_disabled_registration_feature() {
        for (sql, name, features) in [
            (
                "SELECT CURRENT_TIME()",
                "`current_time`",
                &[LanguageFeature::CivilTime][..],
            ),
            (
                "SELECT current_datetime",
                "`current_datetime`",
                &[LanguageFeature::CivilTime][..],
            ),
            (
                "SELECT datetime_add(CURRENT_DATETIME(), INTERVAL 1 DAY)",
                "datetime_add",
                &[LanguageFeature::CivilTime][..],
            ),
            (
                "SELECT date_bucket(DATE '2020-02-15', INTERVAL 1 DAY)",
                "date_bucket",
                &[
                    LanguageFeature::TimeBucketFunctions,
                    LanguageFeature::IntervalType,
                ][..],
            ),
            (
                "SELECT datetime_bucket(DATETIME '2020-02-15 00:00:00', INTERVAL 1 DAY)",
                "datetime_bucket",
                &[
                    LanguageFeature::TimeBucketFunctions,
                    LanguageFeature::IntervalType,
                    LanguageFeature::CivilTime,
                ][..],
            ),
            (
                "SELECT last_day(DATE '2020-02-15')",
                "last_day",
                &[
                    LanguageFeature::AdditionalStringFunctions,
                    LanguageFeature::CivilTime,
                ][..],
            ),
        ] {
            let recorded = format!("ERROR: Function not found: {name} [at 1:8]");
            let mut case = case(sql);
            case.expected = Some(Expected::error(&recorded));
            let evaluation = evaluation(&recorded, RESOLVED_SUCCESSFULLY);
            assert!(
                recorded_missing_builtin_with_disabled_feature(&case, &evaluation).is_some(),
                "{sql}",
            );
            case.config.features.extend(features);
            assert!(
                recorded_missing_builtin_with_disabled_feature(&case, &evaluation).is_none(),
                "enabled registrations must remain compared: {sql}",
            );
            for feature in features {
                case.config.features.remove(feature);
                assert!(
                    recorded_missing_builtin_with_disabled_feature(&case, &evaluation).is_some(),
                    "each registration prerequisite matters: {feature:?}, {sql}",
                );
                case.config.features.insert(*feature);
            }
        }
    }

    #[test]
    fn temporal_registration_overrides_preserve_errors_and_unrelated_calls() {
        for (sql, recorded, actual) in [
            (
                "SELECT TIME_ADD(CURRENT_TIME(), INTERVAL 1 DAY)",
                "ERROR: Function not found: time_add [at 1:8]",
                "ERROR: TIME_ADD does not support the DAY date part [at 1:8]",
            ),
            (
                "SELECT current_datetime()",
                "ERROR: Function not found: current_datetime [at 1:9]",
                RESOLVED_SUCCESSFULLY,
            ),
            (
                "SELECT current_datetime()",
                "ERROR: Function not found: current_time [at 1:8]",
                RESOLVED_SUCCESSFULLY,
            ),
            (
                "SELECT current_datetime()",
                "ERROR: Function not found: current_datetime_extra [at 1:8]",
                RESOLVED_SUCCESSFULLY,
            ),
            (
                "SELECT custom.current_datetime()",
                "ERROR: Function not found: current_datetime [at 1:8]",
                RESOLVED_SUCCESSFULLY,
            ),
            (
                "SELECT 'current_datetime()'",
                "ERROR: Function not found: current_datetime [at 1:8]",
                RESOLVED_SUCCESSFULLY,
            ),
            (
                "SELECT current_datetime()",
                "ERROR: Function not found: current_datetime",
                RESOLVED_SUCCESSFULLY,
            ),
            (
                "SELECT time_bucket(CURRENT_TIME(), INTERVAL 1 SECOND)",
                "ERROR: Function not found: time_bucket [at 1:8]",
                RESOLVED_SUCCESSFULLY,
            ),
        ] {
            assert!(
                recorded_missing_builtin_with_disabled_feature(
                    &case(sql),
                    &evaluation(recorded, actual),
                )
                .is_none(),
                "{sql}: {recorded}; {actual}",
            );
        }
    }

    #[test]
    fn a_missing_builtin_answered_with_its_measured_date_part_refusal_is_overridden() {
        for (sql, recorded, actual) in [
            (
                "SELECT TIME_ADD(CURRENT_TIME(), INTERVAL 1 YEAR)",
                "ERROR: Function not found: time_add; Did you mean date_add? [at 1:8]",
                "ERROR: TIME_ADD does not support the YEAR date part [at 1:8]",
            ),
            (
                "SELECT\n  time_diff(current_time, time '12:34:56.123456', year)",
                "ERROR: Function not found: time_diff; Did you mean date_diff? [at 2:3]",
                "ERROR: TIME_DIFF does not support the YEAR date part when the argument is TIME \
                 type [at 2:3]",
            ),
        ] {
            let mut case = case(sql);
            let evaluation = evaluation(recorded, actual);
            assert!(
                recorded_missing_builtin_answered_with_its_date_part_refusal(&case, &evaluation)
                    .is_some(),
                "{sql}",
            );
            assert!(
                recorded_missing_builtin_with_disabled_feature(&case, &evaluation).is_none(),
                "only successful analysis is the acceptance rule's: {sql}",
            );
            case.config.features.insert(LanguageFeature::CivilTime);
            assert!(
                recorded_missing_builtin_answered_with_its_date_part_refusal(&case, &evaluation)
                    .is_none(),
                "an enabled registration stays compared: {sql}",
            );
        }
    }

    #[test]
    fn a_missing_builtin_override_needs_the_calls_own_date_part_refusal_at_the_call() {
        let year = "SELECT TIME_ADD(CURRENT_TIME(), INTERVAL 1 YEAR)";
        let time_add = "ERROR: Function not found: time_add; Did you mean date_add? [at 1:8]";
        let time_diff = "ERROR: Function not found: time_diff; Did you mean date_diff? [at 1:8]";
        for (sql, recorded, actual) in [
            (
                year,
                time_add,
                "ERROR: TIME_ADD does not support the YEAR date part [at 1:9]",
            ),
            (
                year,
                time_add,
                "ERROR: TIME_ADD does not support the YEAR date part",
            ),
            (
                year,
                time_add,
                "ERROR: DATE_ADD does not support the YEAR date part [at 1:8]",
            ),
            (
                year,
                time_add,
                "ERROR: TIME_ADD does not support the year date part [at 1:8]",
            ),
            (
                year,
                time_add,
                "ERROR: TIME_ADD does not support the WEEK date part [at 1:8]",
            ),
            (
                year,
                time_add,
                "ERROR: TIME_ADD does not support the YEAR date part when the argument is TIME \
                 type [at 1:8]",
            ),
            (
                year,
                time_add,
                "ERROR: EXTRACT from TIME does not support AT TIME ZONE [at 1:8]",
            ),
            (
                year,
                time_add,
                "ERROR: No matching signature for function TIME_ADD [at 1:8]",
            ),
            (year, time_add, RESOLVED_SUCCESSFULLY),
            (
                "SELECT TIME_ADD(CURRENT_TIME(), INTERVAL 1 HOUR)",
                time_add,
                "ERROR: TIME_ADD does not support the HOUR date part [at 1:8]",
            ),
            (
                "SELECT TIME_DIFF(CURRENT_TIME, TIME '12:34:56', YEAR)",
                time_diff,
                "ERROR: TIME_DIFF does not support the YEAR date part when the argument is DATE \
                 type [at 1:8]",
            ),
        ] {
            assert!(
                recorded_missing_builtin_answered_with_its_date_part_refusal(
                    &case(sql),
                    &evaluation(recorded, actual),
                )
                .is_none(),
                "{sql}: {actual}",
            );
        }
        assert!(
            recorded_missing_builtin_answered_with_its_date_part_refusal(
                &case("SELECT TIME_DIFF(CURRENT_TIME, TIME '12:34:56', YEAR)"),
                &evaluation(
                    time_diff,
                    "ERROR: TIME_DIFF does not support the YEAR date part when the argument is \
                     TIME type [at 1:8]",
                ),
            )
            .is_some(),
            "the measured operand type is the control for the DATE near miss",
        );
    }

    #[test]
    fn a_recorded_civil_type_or_weekday_gate_answered_with_the_calls_refusal_is_overridden() {
        for (sql, recorded, actual, features) in [
            (
                "select extract(YEAR from time '12:34:56')",
                "ERROR: Type not found: TIME [at 1:26]",
                "ERROR: EXTRACT from TIME does not support the YEAR date part [at 1:8]",
                &[][..],
            ),
            (
                "select extract(hour from datetime '2014-01-01 12:34:56' at time zone 'UTC')",
                "ERROR: Type not found: DATETIME [at 1:26]",
                "ERROR: EXTRACT from DATETIME does not support AT TIME ZONE [at 1:8]",
                &[][..],
            ),
            (
                "select\n  time_trunc(current_time,\n             week(monday));",
                "ERROR: Date part arguments are not supported [at 3:19]",
                "ERROR: TIME_TRUNC does not support the WEEK(MONDAY) date part [at 2:3]",
                &[LanguageFeature::CivilTime][..],
            ),
        ] {
            let mut case = case(sql);
            case.config.features.extend(features);
            assert!(
                recorded_gate_error_answered_with_a_date_part_refusal(
                    &case,
                    &evaluation(recorded, actual),
                )
                .is_some(),
                "{sql}",
            );
            case.config
                .features
                .extend([LanguageFeature::CivilTime, LanguageFeature::WeekWithWeekday]);
            assert!(
                recorded_gate_error_answered_with_a_date_part_refusal(
                    &case,
                    &evaluation(recorded, actual),
                )
                .is_none(),
                "an enabled feature stays compared: {sql}",
            );
        }
    }

    #[test]
    fn a_recorded_gate_override_needs_a_matching_refusal_before_the_gate() {
        let sql = "select extract(YEAR from time '12:34:56')";
        for (recorded, actual) in [
            (
                "ERROR: Type not found: TIME [at 1:26]",
                "ERROR: EXTRACT from DATETIME does not support the YEAR date part [at 1:8]",
            ),
            (
                "ERROR: Type not found: TIME [at 1:26]",
                "ERROR: EXTRACT from TIME does not support the YEAR date part [at 1:30]",
            ),
            (
                "ERROR: Type not found: TIME [at 1:26]",
                "ERROR: EXTRACT from TIME does not support the YEAR date part",
            ),
            (
                "ERROR: Type not found: TIME [at 1:26]",
                "ERROR: TIME_TRUNC does not support the YEAR date part [at 1:8]",
            ),
            (
                "ERROR: Type not found: TIMESTAMP [at 1:26]",
                "ERROR: EXTRACT from TIMESTAMP does not support the YEAR date part [at 1:8]",
            ),
            (
                "ERROR: Date part arguments are not supported [at 1:26]",
                "ERROR: EXTRACT from TIME does not support the WEEK(MONDAY) date part [at 1:8]",
            ),
            (
                "ERROR: Type not found: TIME [at 1:26]",
                "ERROR: EXTRACT from TIME does not support the YEAR date part [at 1:26]",
            ),
            (
                "ERROR: Type not found: TIME [at 1:26]",
                RESOLVED_SUCCESSFULLY,
            ),
        ] {
            assert!(
                recorded_gate_error_answered_with_a_date_part_refusal(
                    &case(sql),
                    &evaluation(recorded, actual),
                )
                .is_none(),
                "{recorded}; {actual}",
            );
        }
    }

    #[test]
    fn a_recorded_gate_override_needs_the_measured_part_of_the_call_containing_the_gate() {
        let two_calls = "select extract(hour from time '01:02:03'), extract(year from time \
                         '01:02:03')";
        for (sql, recorded, actual) in [
            (
                "select extract(hour from time '12:34:56')",
                "ERROR: Type not found: TIME [at 1:26]",
                "ERROR: EXTRACT from TIME does not support the HOUR date part [at 1:8]",
            ),
            (
                two_calls,
                "ERROR: Type not found: TIME [at 1:26]",
                "ERROR: EXTRACT from TIME does not support the YEAR date part [at 1:8]",
            ),
            (
                two_calls,
                "ERROR: Type not found: TIME [at 1:26]",
                "ERROR: EXTRACT from TIME does not support the YEAR date part [at 1:44]",
            ),
            (
                "select extract(YEAR from time '12:34:56' at time zone 'UTC')",
                "ERROR: Type not found: TIME [at 1:26]",
                "ERROR: EXTRACT from TIME does not support the YEAR date part [at 1:8]",
            ),
            (
                "select extract(YEAR from time '12:34:56')",
                "ERROR: Type not found: TIME [at 1:26]",
                "ERROR: EXTRACT from TIME does not support AT TIME ZONE [at 1:8]",
            ),
        ] {
            assert!(
                recorded_gate_error_answered_with_a_date_part_refusal(
                    &case(sql),
                    &evaluation(recorded, actual),
                )
                .is_none(),
                "{sql}: {actual}",
            );
        }
        assert!(
            recorded_gate_error_answered_with_a_date_part_refusal(
                &case(two_calls),
                &evaluation(
                    "ERROR: Type not found: TIME [at 1:26]",
                    "ERROR: EXTRACT from TIME does not support the HOUR date part [at 1:8]",
                ),
            )
            .is_none(),
            "HOUR from TIME is accepted by BigQuery, so it is never a measured refusal",
        );
    }

    #[test]
    fn extended_signature_diagnostics_only_add_the_operand_type() {
        let mut case = case("SELECT TIME_DIFF(CURRENT_TIME, TIME '01:02:03', DAY)");
        let recorded = "ERROR: TIME_DIFF does not support the DAY date part [at 1:8]";
        let actual = "ERROR: TIME_DIFF does not support the DAY date part when the argument is TIME type [at 1:8]";
        assert!(
            recorded_date_part_error_without_extended_signature(
                &case,
                &evaluation(recorded, actual),
            )
            .is_some(),
        );
        for changed in [
            actual.replace("1:8", "1:9"),
            actual.replace("DAY", "YEAR"),
            actual.replace("TIME_DIFF", "DATETIME_DIFF"),
            actual.replace("TIME type", "INT64 type"),
            recorded.to_string(),
            RESOLVED_SUCCESSFULLY.to_string(),
        ] {
            assert!(
                recorded_date_part_error_without_extended_signature(
                    &case,
                    &evaluation(recorded, &changed),
                )
                .is_none(),
                "{changed}",
            );
        }
        case.config
            .features
            .insert(LanguageFeature::ExtendedDateTimeSignatures);
        assert!(
            recorded_date_part_error_without_extended_signature(
                &case,
                &evaluation(recorded, actual),
            )
            .is_none(),
        );
    }
}
