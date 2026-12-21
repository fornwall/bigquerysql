use crate::analyzer::{Analyzer, Scope, types};
use crate::ascii::AsciiCase as _;
use crate::ast;
use crate::error::{Error, Result, Span};
use crate::function::BuiltinFunction;
use crate::resolved as r;
use crate::types::{DateTimestampPart, Type};

impl Analyzer<'_> {
    pub(super) fn resolve_extract(
        &mut self,
        part: &ast::Expr,
        source: &ast::Expr,
        time_zone: Option<&ast::Expr>,
        span: Span,
        scope: &Scope,
    ) -> Result<r::Expr> {
        let source_expr = self.resolve_expr(source, scope)?;
        let source_ty = source_expr.ty().clone();

        let date_part = match resolve_date_part_argument(part) {
            Ok(p) => p,
            Err(date_part_error) => {
                if !is_extractable_source(&source_ty) {
                    return Err(Error::type_mismatch(
                        Some(source.span()),
                        format!(
                            "EXTRACT does not support arguments of type: {}",
                            source_ty.short_type_name()
                        ),
                    ));
                }
                return Err(date_part_error);
            }
        };

        let form = ExtractForm::of(date_part);
        match form {
            ExtractForm::Date | ExtractForm::Time => {
                if matches!(source_ty, Type::Date | Type::Time) {
                    return Err(unsupported_date_part(&source_ty, date_part, span));
                }
            }
            ExtractForm::Datetime => {
                if source_ty != Type::Timestamp {
                    return Err(unsupported_date_part(&source_ty, date_part, span));
                }
            }
            ExtractForm::Generic => {}
        }

        let mut args = vec![source_expr];
        if form.carries_part_argument() {
            args.push(date_part_literal(date_part));
        }

        if let Some(zone) = time_zone {
            if matches!(source_ty, Type::Date | Type::Time | Type::Datetime) {
                return Err(Error::invalid_clause_argument(
                    Some(span),
                    format!(
                        "EXTRACT from {} does not support AT TIME ZONE",
                        source_ty.short_type_name()
                    ),
                ));
            }
            args.push(self.resolve_expr(zone, scope)?);
        }

        if types::is_string_literal(&args[0]) {
            return Err(Error::type_mismatch(
                Some(span),
                "EXTRACT does not support literal STRING arguments",
            ));
        }

        let source_span = source.span();
        let call = self.resolve_operator(
            form.builtin(),
            args,
            &|index| (index == 0).then_some(source_span),
            span,
        )?;
        check_extract_post_resolution(&source_ty, date_part, form, span)?;
        Ok(call)
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ExtractForm {
    Date,
    Time,
    Datetime,
    Generic,
}

impl ExtractForm {
    const fn of(part: DateTimestampPart) -> Self {
        match part {
            DateTimestampPart::Date => Self::Date,
            DateTimestampPart::Time => Self::Time,
            DateTimestampPart::Datetime => Self::Datetime,
            _ => Self::Generic,
        }
    }

    const fn builtin(self) -> BuiltinFunction {
        match self {
            Self::Date => BuiltinFunction::InternalExtractDate,
            Self::Time => BuiltinFunction::InternalExtractTime,
            Self::Datetime => BuiltinFunction::InternalExtractDatetime,
            Self::Generic => BuiltinFunction::InternalExtract,
        }
    }

    const fn carries_part_argument(self) -> bool {
        matches!(self, Self::Generic)
    }
}

fn is_extractable_source(ty: &Type) -> bool {
    matches!(
        ty,
        Type::Timestamp | Type::Date | Type::Time | Type::Datetime | Type::Interval
    )
}

fn unsupported_date_part(source: &Type, part: DateTimestampPart, span: Span) -> Error {
    Error::invalid_clause_argument(
        Some(span),
        format!(
            "EXTRACT from {} does not support the {} date part",
            source.short_type_name(),
            part.to_sql()
        ),
    )
}

pub(super) fn date_part_literal(part: DateTimestampPart) -> r::Expr {
    types::lit(r::Value::DatePart(part), Type::DatePart)
}

fn check_extract_post_resolution(
    source: &Type,
    part: DateTimestampPart,
    form: ExtractForm,
    span: Span,
) -> Result<()> {
    use DateTimestampPart::{
        Day, DayOfWeek, DayOfYear, Hour, IsoWeek, IsoYear, Microsecond, Millisecond, Minute, Month,
        Nanosecond, Quarter, Second, Week, WeekFriday, WeekMonday, WeekSaturday, WeekThursday,
        WeekTuesday, WeekWednesday, Year,
    };
    if form != ExtractForm::Generic {
        return Ok(());
    }
    let valid = match source {
        Type::Date => matches!(
            part,
            Year | IsoYear
                | Quarter
                | Month
                | Week
                | WeekMonday
                | WeekTuesday
                | WeekWednesday
                | WeekThursday
                | WeekFriday
                | WeekSaturday
                | IsoWeek
                | Day
                | DayOfWeek
                | DayOfYear
        ),
        Type::Time => matches!(
            part,
            Nanosecond | Microsecond | Millisecond | Second | Minute | Hour
        ),
        _ => true,
    };
    if valid {
        Ok(())
    } else {
        Err(unsupported_date_part(source, part, span))
    }
}

pub(super) fn resolve_date_part_argument(part: &ast::Expr) -> Result<DateTimestampPart> {
    let (name, weekday) = match part.unparenthesized() {
        ast::Expr::Path(path) => {
            if path.names.len() != 1 {
                return Err(invalid_date_part_name(false, &path.to_sql(), path.span));
            }
            (&path.names[0], None)
        }
        ast::Expr::FunctionCall {
            name,
            chained_base,
            args,
            distinct,
            modifiers,
            span,
            ..
        } => {
            if name.names.len() != 1 {
                return Err(invalid_date_part_name(true, &name.to_sql(), name.span));
            }
            if args.len() != 1 || *distinct || modifiers.is_some() || chained_base.is_some() {
                return Err(Error::invalid_clause_argument(
                    Some(super::call_error_span(chained_base.as_deref(), name, *span)),
                    format!(
                        "Found invalid date part argument function call syntax for {}()",
                        name.to_sql()
                    ),
                ));
            }
            let ast::Expr::Path(arg_path) = args[0].unparenthesized() else {
                return Err(Error::invalid_clause_argument(
                    Some(args[0].span()),
                    format!(
                        "Found invalid date part argument syntax in argument of {}",
                        name.to_sql()
                    ),
                ));
            };
            if arg_path.names.len() != 1 {
                return Err(Error::invalid_clause_argument(
                    Some(arg_path.span),
                    format!(
                        "A valid date part argument is required, but found {}",
                        arg_path.to_sql()
                    ),
                ));
            }
            (&name.names[0], Some(&arg_path.names[0]))
        }
        other => {
            return Err(Error::invalid_clause_argument(
                Some(other.span()),
                "A valid date part name is required",
            ));
        }
    };
    date_part_from_names(name, weekday)
}

pub(super) fn resolve_date_part_identifier(name: &ast::Identifier) -> Result<DateTimestampPart> {
    date_part_from_names(name, None)
}

fn date_part_from_names(
    name: &ast::Identifier,
    weekday: Option<&ast::Identifier>,
) -> Result<DateTimestampPart> {
    let mut part_value = match DateTimestampPart::parse(&name.name) {
        Some(p) if !p.is_spelled_out_weekday() => p,
        _ => return Err(invalid_date_part_name(false, &name.name, name.span)),
    };

    if let Some(weekday) = weekday {
        if part_value != DateTimestampPart::Week {
            return Err(Error::invalid_clause_argument(
                Some(weekday.span),
                format!(
                    "Date part arguments are not supported for {}, but found {}",
                    part_value.name(),
                    weekday.name
                ),
            ));
        }
        part_value = match weekday.name.to_upper().as_str() {
            "SUNDAY" => DateTimestampPart::Week,
            "MONDAY" => DateTimestampPart::WeekMonday,
            "TUESDAY" => DateTimestampPart::WeekTuesday,
            "WEDNESDAY" => DateTimestampPart::WeekWednesday,
            "THURSDAY" => DateTimestampPart::WeekThursday,
            "FRIDAY" => DateTimestampPart::WeekFriday,
            "SATURDAY" => DateTimestampPart::WeekSaturday,
            _ => {
                return Err(Error::invalid_clause_argument(
                    Some(weekday.span),
                    format!(
                        "A valid date part argument for {} is required, but found {}",
                        part_value.name(),
                        weekday.name
                    ),
                ));
            }
        };
    }
    Ok(part_value)
}

fn invalid_date_part_name(comma: bool, found: &str, span: Span) -> Error {
    Error::invalid_clause_argument(
        Some(span),
        format!(
            "A valid date part name is required{} but found {found}",
            if comma { "," } else { "" }
        ),
    )
}
