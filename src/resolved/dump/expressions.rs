use super::*;

impl Expr {
    pub(in crate::resolved) fn dump(&self, out: &mut dyn fmt::Write, depth: usize) -> fmt::Result {
        match self {
            Expr::Literal {
                value,
                ty,
                has_explicit_type,
                float_literal_id: _,
            } => {
                write!(out, "Literal({value:?}")?;
                if *has_explicit_type {
                    out.write_str(", has_explicit_type")?;
                }
                write!(out, ") [{ty}]")
            }
            Expr::ColumnRef {
                column: c,
                is_correlated,
            } => {
                let correlated = if *is_correlated { ", correlated" } else { "" };
                write!(out, "ColumnRef({}{correlated}) [{}]", Col(c), c.ty)
            }
            Expr::CatalogColumnRef { name, ty } => write!(out, "CatalogColumnRef({name}) [{ty}]"),
            Expr::ArgumentRef {
                name,
                ty,
                argument_kind,
                parse_location: _,
            } => match argument_kind {
                ArgumentKind::Scalar => write!(out, "ArgumentRef({name}) [{ty}]"),
                kind => write!(out, "ArgumentRef({name}, {}) [{ty}]", kind.label()),
            },
            Expr::FunctionCall {
                hint_list,
                function,
                written_alias: _,
                args,
                ty,
                error_mode,
                signature: _,
                collation_list: _,
            } => {
                dump_call(out, depth, function, args, false, *error_mode, ty)?;
                dump_inline_hints(out, depth, hint_list)
            }
            Expr::AggregateFunctionCall(call) => {
                let AggregateCall {
                    hint_list,
                    function,
                    written_alias: _,
                    args,
                    distinct,
                    null_handling,
                    where_expr,
                    having_modifier,
                    multi_level,
                    order_by_item_list,
                    limit,
                    ty,
                    error_mode,
                    signature: _,
                    collation_list: _,
                } = &**call;
                dump_call(out, depth, function, args, *distinct, *error_mode, ty)?;
                dump_filter_and_null_handling(out, depth, where_expr.as_deref(), *null_handling)?;
                if let Some(having) = having_modifier {
                    let kind = match having.kind {
                        AggregateHavingModifierKind::Max => "MAX",
                        AggregateHavingModifierKind::Min => "MIN",
                    };
                    write!(out, " HAVING {kind} ")?;
                    having.expr.dump(out, depth)?;
                }
                if !order_by_item_list.is_empty() {
                    out.write_str(" ORDER BY ")?;
                    for (i, item) in order_by_item_list.iter().enumerate() {
                        if i > 0 {
                            out.write_str(", ")?;
                        }
                        write!(out, "{}", Key(&item.column_ref))?;
                        if item.is_descending {
                            out.write_str(" DESC")?;
                        }
                        dump_null_order(out, item.null_order)?;
                    }
                }
                if let Some(limit) = limit {
                    out.write_str(" LIMIT ")?;
                    limit.dump(out, depth)?;
                }
                if let Some(grouping) = multi_level {
                    let AggregateGrouping {
                        group_by_list,
                        hint_list: group_by_hint_list,
                        aggregate_list: group_by_aggregate_list,
                        having_expr,
                    } = grouping.as_ref();
                    out.write_str(" GROUP BY ")?;
                    dump_inline_computed_columns(out, depth, group_by_list)?;
                    dump_inline_hints(out, depth, group_by_hint_list)?;
                    out.write_str(" AGGREGATES ")?;
                    dump_inline_computed_columns(out, depth, group_by_aggregate_list)?;
                    if let Some(predicate) = having_expr {
                        out.write_str(" HAVING ")?;
                        predicate.dump(out, depth)?;
                    }
                }
                dump_inline_hints(out, depth, hint_list)
            }
            Expr::ArrayAggregate(array) => {
                write!(
                    out,
                    "ArrayAggregate(element={}) [",
                    Col(&array.element_column)
                )?;
                array.array.dump(out, depth)?;
                out.write_str("] PRECOMPUTE ")?;
                dump_inline_computed_columns(
                    out,
                    depth,
                    &array.pre_aggregate_computed_column_list,
                )?;
                out.write_str(" AGGREGATE ")?;
                array.aggregate.dump(out, depth)
            }
            Expr::AnalyticFunctionCall(call) => {
                let AnalyticCall {
                    hint_list,
                    function,
                    written_alias: _,
                    args,
                    distinct,
                    null_handling,
                    where_expr,
                    window_frame,
                    ty,
                    error_mode,
                    signature: _,
                    collation_list: _,
                } = &**call;
                dump_call(out, depth, function, args, *distinct, *error_mode, ty)?;
                dump_filter_and_null_handling(out, depth, where_expr.as_deref(), *null_handling)?;
                if let Some(frame) = window_frame {
                    write!(out, " OVER ({}", frame.unit.label())?;
                    out.write_str(" BETWEEN ")?;
                    dump_frame_expr(out, depth, &frame.start)?;
                    out.write_str(" AND ")?;
                    dump_frame_expr(out, depth, &frame.end)?;
                    out.write_char(')')?;
                }
                dump_inline_hints(out, depth, hint_list)
            }
            Expr::Parameter {
                binding,
                ty,
                declaration,
            } => {
                let reference = match binding {
                    ParameterBinding::Name(name) => format!("@{name}"),
                    ParameterBinding::Position(position) => format!("?{position}"),
                };
                match declaration {
                    ParameterDeclaration::Declared => write!(out, "Parameter({reference}) [{ty}]"),
                    ParameterDeclaration::UndeclaredUntyped(span) => write!(
                        out,
                        "Parameter({reference} untyped {}-{}) [{ty}]",
                        span.start, span.end
                    ),
                    ParameterDeclaration::UndeclaredInferred(span) => write!(
                        out,
                        "Parameter({reference} inferred {}-{}) [{ty}]",
                        span.start, span.end
                    ),
                }
            }
            Expr::Constant { constant, ty } => {
                write!(out, "Constant({}) [{ty}]", constant.full_name())
            }
            Expr::SystemVariable { name_path, ty } => {
                write!(out, "SystemVariable({}, type={ty})", name_path.join("."))
            }
            Expr::Cast {
                collation,
                expr,
                ty,
                return_null_on_error,
                format,
            } => {
                let name = if *return_null_on_error {
                    "SafeCast"
                } else {
                    "Cast"
                };
                write!(out, "{name}(")?;
                expr.dump(out, depth)?;
                if let Some(format) = format {
                    out.write_str(", format=")?;
                    format.format.dump(out, depth)?;
                    if let Some(time_zone) = &format.time_zone {
                        out.write_str(", time_zone=")?;
                        time_zone.dump(out, depth)?;
                    }
                }
                write!(out, ") [{ty}]")?;
                if collation.is_specified() {
                    write!(out, " COLLATE {}", DumpCollation(collation))?;
                }
                Ok(())
            }
            Expr::MakeStruct { fields, ty } => {
                out.write_str("MakeStruct(")?;
                dump_comma(out, depth, fields)?;
                write!(out, ") [{ty}]")
            }
            Expr::MakeProto { fields, ty } => {
                out.write_str("MakeProto(")?;
                for (index, field) in fields.iter().enumerate() {
                    if index > 0 {
                        out.write_str(", ")?;
                    }
                    write!(out, "{} := ", field.field.name())?;
                    field.expr.dump(out, depth)?;
                }
                write!(out, ") [{ty}]")
            }
            Expr::GetStructField {
                expr,
                field_idx,
                ty,
                field_expr_is_positional,
            } => {
                out.write_str("GetStructField(")?;
                expr.dump(out, depth)?;
                write!(out, ", {field_idx}")?;
                if *field_expr_is_positional {
                    out.write_str(", positional")?;
                }
                write!(out, ") [{ty}]")
            }
            Expr::GetProtoField {
                expr,
                field,
                get_has_bit,
                ty,
            } => {
                out.write_str("GetProtoField(")?;
                expr.dump(out, depth)?;
                write!(out, ", {}", field.name())?;
                if *get_has_bit {
                    out.write_str(", has_bit")?;
                }
                write!(out, ") [{ty}]")
            }
            Expr::GetJsonField {
                expr,
                field_name,
                ty,
            } => {
                out.write_str("GetJsonField(")?;
                expr.dump(out, depth)?;
                write!(out, ", {field_name}) [{ty}]")
            }
            Expr::WithExpr(with_expr) => {
                out.write_str("WithExpr(")?;
                for assignment in &with_expr.assignment_list {
                    write!(
                        out,
                        "{}#{} := ",
                        assignment.column.name, assignment.column.id
                    )?;
                    assignment.expr.dump(out, depth)?;
                    out.write_str(", ")?;
                }
                with_expr.expr.dump(out, depth)?;
                write!(out, ") [{}]", with_expr.ty)
            }
            Expr::GraphGetElementProperty(property) => {
                out.write_str("GraphGetElementProperty(")?;
                property.expr.dump(out, depth)?;
                write!(out, ", {}) [{}]", property.property.name(), property.ty)
            }
            Expr::SubqueryExpr(s) => {
                write!(out, "SubqueryExpr({}) [{}]", s.subquery_type.label(), s.ty)?;
                if !s.parameter_list.is_empty() {
                    out.write_char('\n')?;
                    indent(out, depth + 1)?;
                    out.write_str("parameter_list: ")?;
                    write!(out, "{}", Keys(&s.parameter_list))?;
                }
                if let Some(in_expr) = &s.in_expr {
                    out.write_char('\n')?;
                    indent(out, depth + 1)?;
                    out.write_str("in_expr: ")?;
                    in_expr.dump(out, depth + 1)?;
                }
                out.write_char('\n')?;
                dump_hint_lines(out, depth + 1, "hints", &s.hint_list)?;
                write_line!(out, depth + 1, "subquery:")?;
                let mut subquery = String::new();
                s.subquery.dump(&mut subquery, depth + 2)?;
                subquery.pop();
                out.write_str(&subquery)
            }
        }
    }
}

fn write_error_mode(out: &mut dyn fmt::Write, mode: ErrorMode, followed: bool) -> fmt::Result {
    if matches!(mode, ErrorMode::SafeErrorMode) {
        write!(out, "{{SAFE_ERROR_MODE}}")?;
        if followed {
            out.write_char(' ')?;
        }
    }
    Ok(())
}

fn dump_call(
    out: &mut dyn fmt::Write,
    depth: usize,
    function: &crate::Function,
    args: &[Expr],
    distinct: bool,
    mode: ErrorMode,
    ty: &Type,
) -> fmt::Result {
    write!(out, "{function}(")?;
    write_error_mode(out, mode, distinct || !args.is_empty())?;
    if distinct {
        out.write_str("DISTINCT ")?;
    }
    dump_comma(out, depth, args)?;
    write!(out, ") [{ty}]")
}

fn dump_filter_and_null_handling(
    out: &mut dyn fmt::Write,
    depth: usize,
    where_expr: Option<&Expr>,
    null_handling: NullHandlingModifier,
) -> fmt::Result {
    if let Some(predicate) = where_expr {
        out.write_str(" WHERE ")?;
        predicate.dump(out, depth)?;
    }
    match null_handling.label() {
        Some(label) => write!(out, " {label}"),
        None => Ok(()),
    }
}

fn dump_inline_computed_columns(
    out: &mut dyn fmt::Write,
    depth: usize,
    computed_columns: &[ComputedColumn],
) -> fmt::Result {
    out.write_char('[')?;
    for (index, computed) in computed_columns.iter().enumerate() {
        if index > 0 {
            out.write_str(", ")?;
        }
        write!(out, "{} := ", Col(&computed.column))?;
        computed.expr.dump(out, depth)?;
    }
    out.write_char(']')
}

fn dump_frame_expr(
    out: &mut dyn fmt::Write,
    depth: usize,
    boundary: &WindowFrameExpr,
) -> fmt::Result {
    out.write_str(boundary.boundary_type().label())?;
    if let Some(offset) = boundary.offset() {
        out.write_char(' ')?;
        offset.dump(out, depth)?;
    }
    Ok(())
}
