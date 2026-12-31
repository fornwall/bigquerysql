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

        use Type::*;
        let date_part = match resolve_date_part_argument(&extract.part) {
            Err(_) if !matches!(source_ty, Timestamp | Date | Time | Datetime | Interval) => {
                let message = format!("EXTRACT does not support arguments of type: {source_ty:#}");
                return Err(mismatch!(source.span(), "{message}"));
            }
            date_part => date_part?,
        };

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
            if matches!(source_ty, Date | Time | Datetime) {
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
    let part = part.to_sql();
    invalid!(
        span,
        "EXTRACT from {source:#} does not support the {part} date part"
    )
}

pub(super) fn date_part_literal(part: DateTimestampPart) -> r::Expr {
    r::Expr::literal(r::Value::DatePart(part), Type::DatePart)
}

fn source_has_part(source: &Type, part: DateTimestampPart) -> bool {
    use DateTimestampPart::*;
    let of_a_day = matches!(
        part,
        Nanosecond | Microsecond | Millisecond | Second | Minute | Hour
    );
    match (source, part) {
        (Type::Date | Type::Time, Date | Time) => false,
        (_, Datetime) => *source == Type::Timestamp,
        (Type::Date, _) => !of_a_day && part != Picosecond,
        (Type::Time, _) => of_a_day,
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
            let Some([arg]) = is_plain.then_some(&call.args[..]) else {
                reject!(
                    call_error_span(call, call.span),
                    "Found invalid date part argument function call syntax for {written}()"
                );
            };
            let ast::Expr::Path(path) = arg.unparenthesized() else {
                reject!(
                    arg.span(),
                    "Found invalid date part argument syntax in argument of {written}"
                );
            };
            let [weekday] = &path.names[..] else {
                let (at, found) = (path.span, path.to_sql());
                reject!(
                    at,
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
        let (at, part) = (weekday.span, part_value.name());
        if part_value != DateTimestampPart::Week {
            reject!(
                at,
                "Date part arguments are not supported for {part}, but found {weekday}"
            );
        }
        if !weekday.name.eq_ignore_case("SUNDAY") {
            let Some(named) = DateTimestampPart::parse(&format!("WEEK_{weekday}")) else {
                reject!(
                    at,
                    "A valid date part argument for {part} is required, but found {weekday}"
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
