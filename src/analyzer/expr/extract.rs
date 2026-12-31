use super::*;
use crate::types::DateTimestampPart;

impl Analyzer<'_> {
    pub(super) fn resolve_extract(
        &mut self,
        extract: &ast::ExtractExpression,
        scope: &Scope,
    ) -> Result<r::Expr> {
        let (source, span) = (&extract.source, extract.span);
        let source_expr = self.resolve_expr(source, scope)?;
        let source_ty = source_expr.ty().clone();

        let date_part = resolve_date_part_argument(&extract.part).map_err(|error| {
            use Type::*;
            if matches!(source_ty, Timestamp | Date | Time | Datetime | Interval) {
                return error;
            }
            mismatch!(
                source.span(),
                "EXTRACT does not support arguments of type: {source_ty:#}"
            )
        })?;

        let function = match date_part {
            DateTimestampPart::Date => BuiltinFunction::InternalExtractDate,
            DateTimestampPart::Time => BuiltinFunction::InternalExtractTime,
            DateTimestampPart::Datetime => BuiltinFunction::InternalExtractDatetime,
            _ => BuiltinFunction::InternalExtract,
        };
        let takes_part = function == BuiltinFunction::InternalExtract;
        let supported = source_has_part(&source_ty, date_part);
        if !takes_part && !supported {
            return Err(unsupported_date_part(&source_ty, date_part, span));
        }

        let mut args = vec![source_expr];
        if takes_part {
            args.push(date_part_literal(date_part));
        }

        if let Some(zone) = &extract.time_zone {
            if matches!(source_ty, Type::Date | Type::Time | Type::Datetime) {
                reject!(
                    span,
                    "EXTRACT from {source_ty:#} does not support AT TIME ZONE"
                );
            }
            args.push(self.resolve_expr(zone, scope)?);
        }

        if types::is_string_literal(&args[0]) {
            return Err(mismatch!(
                span,
                "EXTRACT does not support literal STRING arguments"
            ));
        }

        let source_argument = CallArguments::new(Some(source), &[]);
        let call = self.resolve_operator(function, args, source_argument.into(), span)?;
        if !supported {
            return Err(unsupported_date_part(&source_ty, date_part, span));
        }
        Ok(call)
    }
}

fn unsupported_date_part(source: &Type, part: DateTimestampPart, span: Span) -> Error {
    invalid!(
        span,
        "EXTRACT from {source:#} does not support the {} date part",
        part.to_sql()
    )
}

pub(super) fn date_part_literal(part: DateTimestampPart) -> r::Expr {
    r::Expr::literal(r::Value::DatePart(part), Type::DatePart)
}

fn source_has_part(source: &Type, part: DateTimestampPart) -> bool {
    use DateTimestampPart::*;
    match (source, part) {
        (Type::Date | Type::Time, Date | Time) => false,
        (_, Datetime) => *source == Type::Timestamp,
        (Type::Date, _) => !matches!(
            part,
            Picosecond | Nanosecond | Microsecond | Millisecond | Second | Minute | Hour
        ),
        (Type::Time, _) => matches!(
            part,
            Nanosecond | Microsecond | Millisecond | Second | Minute | Hour
        ),
        _ => true,
    }
}

pub(super) fn resolve_date_part_argument(part: &ast::Expr) -> Result<DateTimestampPart> {
    let (name, weekday) = match part.unparenthesized() {
        ast::Expr::Path(path) => {
            let [name] = &path.names[..] else {
                return Err(invalid_date_part_name("", &path.to_sql(), path.span));
            };
            (name, None)
        }
        ast::Expr::FunctionCall(call) => {
            let written = call.name.to_sql();
            let [name] = &call.name.names[..] else {
                return Err(invalid_date_part_name(",", &written, call.name.span));
            };
            let is_plain =
                !call.distinct && call.modifiers.is_none() && call.chained_base.is_none();
            let arg = match &call.args[..] {
                [arg] if is_plain => arg,
                _ => reject!(
                    call_error_span(call, call.span),
                    "Found invalid date part argument function call syntax for {written}()"
                ),
            };
            let ast::Expr::Path(path) = arg.unparenthesized() else {
                reject!(
                    arg.span(),
                    "Found invalid date part argument syntax in argument of {written}"
                );
            };
            let [weekday] = &path.names[..] else {
                let found = path.to_sql();
                reject!(
                    path.span,
                    "A valid date part argument is required, but found {found}"
                );
            };
            (name, Some(weekday))
        }
        other => reject!(other.span(), "A valid date part name is required"),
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
        Some(p) if !p.is_named_weekday() => p,
        _ => return Err(invalid_date_part_name("", &name.name, name.span)),
    };

    if let Some(weekday) = weekday {
        if part_value != DateTimestampPart::Week {
            reject!(
                weekday.span,
                "Date part arguments are not supported for {}, but found {weekday}",
                part_value.name()
            );
        }
        if !weekday.name.eq_ignore_case("SUNDAY") {
            let Some(named) = DateTimestampPart::parse(&format!("WEEK_{weekday}")) else {
                reject!(
                    weekday.span,
                    "A valid date part argument for {} is required, but found {weekday}",
                    part_value.name()
                );
            };
            part_value = named;
        }
    }
    Ok(part_value)
}

fn invalid_date_part_name(comma: &str, found: &str, span: Span) -> Error {
    invalid!(
        span,
        "A valid date part name is required{comma} but found {found}"
    )
}
