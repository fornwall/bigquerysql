use super::*;

/// Prints a literal's value, naming an interval once rather than for its variant and its type.
struct LiteralValue<'a>(&'a Value);

impl fmt::Debug for LiteralValue<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let (name, values) = match self.0 {
            Value::Interval(interval) => return write!(f, "{interval:?}"),
            Value::Array(values) => ("Array", values),
            Value::Struct(values) => ("Struct", values),
            value => return write!(f, "{value:?}"),
        };
        write!(f, "{name}(")?;
        f.debug_list()
            .entries(values.iter().map(LiteralValue))
            .finish()?;
        f.write_str(")")
    }
}

impl Expr {
    pub(super) fn dump(&self, d: &mut Dumper) {
        match self {
            Expr::Literal {
                value,
                ty,
                has_explicit_type,
                ..
            } => {
                let explicit = text_if(*has_explicit_type, ", has_explicit_type");
                let value = LiteralValue(value);
                write!(d, "Literal({value:?}{explicit}) [{ty}]");
            }
            Expr::ColumnRef {
                column: c,
                is_correlated,
            } => {
                let correlated = text_if(*is_correlated, ", correlated");
                write!(d, "ColumnRef({}{correlated}) [{}]", column(c), c.ty);
            }
            Expr::CatalogColumnRef { name, ty } => write!(d, "CatalogColumnRef({name}) [{ty}]"),
            Expr::ArgumentRef {
                name,
                ty,
                argument_kind,
                ..
            } => match argument_kind {
                ArgumentKind::Scalar => write!(d, "ArgumentRef({name}) [{ty}]"),
                kind => write!(d, "ArgumentRef({name}, {}) [{ty}]", kind.label()),
            },
            Expr::FunctionCall {
                hint_list,
                function,
                args,
                ty,
                error_mode,
                ..
            } => {
                d.call(function, args, false, *error_mode, ty);
                d.inline_hints(hint_list);
            }
            Expr::AggregateFunctionCall(call) => call.dump(d),
            Expr::ArrayAggregate(array) => {
                write!(
                    d,
                    "ArrayAggregate(element={}) [",
                    column(&array.element_column)
                );
                array.array.dump(d);
                write!(d, "] PRECOMPUTE ");
                d.inline_computed_columns(&array.pre_aggregate_computed_column_list);
                write!(d, " AGGREGATE ");
                array.aggregate.dump(d);
            }
            Expr::AnalyticFunctionCall(call) => {
                d.call(
                    &call.function,
                    &call.args,
                    call.distinct,
                    call.error_mode,
                    &call.ty,
                );
                d.filter_and_null_handling(call.where_expr.as_deref(), call.null_handling);
                if let Some(frame) = &call.window_frame {
                    write!(d, " OVER ({} BETWEEN ", frame.unit.label());
                    d.frame_boundary(&frame.start);
                    write!(d, " AND ");
                    d.frame_boundary(&frame.end);
                    write!(d, ")");
                }
                d.inline_hints(&call.hint_list);
            }
            Expr::Parameter {
                binding,
                ty,
                declaration,
            } => {
                match binding {
                    ParameterBinding::Name(name) => write!(d, "Parameter(@{name}"),
                    ParameterBinding::Position(position) => write!(d, "Parameter(?{position}"),
                }
                if let Some(span) = declaration.span() {
                    let source = if declaration.is_untyped() {
                        "untyped"
                    } else {
                        "inferred"
                    };
                    write!(d, " {source} {}-{}", span.start, span.end);
                }
                write!(d, ") [{ty}]");
            }
            Expr::Constant { constant, ty } => {
                write!(d, "Constant({}) [{ty}]", constant.full_name());
            }
            Expr::SystemVariable { name_path, ty } => {
                write!(d, "SystemVariable({}, type={ty})", name_path.join("."));
            }
            Expr::Cast {
                collation,
                expr,
                ty,
                return_null_on_error,
                format,
            } => {
                write!(d, "{}Cast(", text_if(*return_null_on_error, "Safe"));
                expr.dump(d);
                if let Some(format) = format {
                    d.clause(", format=", Some(&format.format));
                    d.clause(", time_zone=", format.time_zone.as_ref());
                }
                write!(d, ") [{ty}]{}", collate_clause(collation));
            }
            Expr::MakeStruct { fields, ty } => {
                write!(d, "MakeStruct(");
                d.comma_separated(fields);
                write!(d, ") [{ty}]");
            }
            Expr::MakeProto { fields, ty } => {
                write!(d, "MakeProto(");
                d.separated(fields, ", ", |d, field| {
                    write!(d, "{} := ", field.field.name());
                    field.expr.dump(d);
                });
                write!(d, ") [{ty}]");
            }
            Expr::GetStructField {
                expr,
                field_idx,
                ty,
                field_expr_is_positional,
            } => {
                let positional = text_if(*field_expr_is_positional, ", positional");
                write!(d, "GetStructField(");
                expr.dump(d);
                write!(d, ", {field_idx}{positional}) [{ty}]");
            }
            Expr::GetProtoField {
                expr,
                field,
                get_has_bit,
                ty,
            } => {
                let has_bit = text_if(*get_has_bit, ", has_bit");
                write!(d, "GetProtoField(");
                expr.dump(d);
                write!(d, ", {}{has_bit}) [{ty}]", field.name());
            }
            Expr::GetJsonField {
                expr,
                field_name,
                ty,
            } => {
                write!(d, "GetJsonField(");
                expr.dump(d);
                write!(d, ", {field_name}) [{ty}]");
            }
            Expr::WithExpr(with_expr) => {
                write!(d, "WithExpr(");
                for assignment in &with_expr.assignment_list {
                    write!(d, "{} := ", definition(&assignment.column));
                    assignment.expr.dump(d);
                    write!(d, ", ");
                }
                with_expr.expr.dump(d);
                write!(d, ") [{}]", with_expr.ty);
            }
            Expr::GraphGetElementProperty(property) => {
                write!(d, "GraphGetElementProperty(");
                property.expr.dump(d);
                write!(d, ", {}) [{}]", property.property.name(), property.ty);
            }
            Expr::SubqueryExpr(s) => {
                write!(d, "SubqueryExpr({}) [{}]", s.subquery_type.label(), s.ty);
                d.nest(|d| {
                    if !s.parameter_list.is_empty() {
                        line!(d, "parameter_list: {}", keys(&s.parameter_list));
                    }
                    d.exprs("in_expr", s.in_expr.as_deref());
                    d.hints("hints", &s.hint_list);
                    d.scans("subquery", [&*s.subquery]);
                });
            }
        }
    }
}

impl AggregateCall {
    fn dump(&self, d: &mut Dumper) {
        d.call(
            &self.function,
            &self.args,
            self.distinct,
            self.error_mode,
            &self.ty,
        );
        d.filter_and_null_handling(self.where_expr.as_deref(), self.null_handling);
        if let Some(having) = &self.having_modifier {
            d.clause(
                &format!(" HAVING {} ", having.kind.label()),
                Some(&having.expr),
            );
        }
        if !self.order_by_item_list.is_empty() {
            let items = joined(&self.order_by_item_list, ", ", |f, item| {
                f.write_fmt(format_args!(
                    "{}{}{}",
                    key(&item.column_ref),
                    text_if(item.is_descending, " DESC"),
                    null_order(item.null_order)
                ))
            });
            write!(d, " ORDER BY {items}");
        }
        d.clause(" LIMIT ", self.limit.as_deref());
        if let Some(grouping) = &self.multi_level {
            write!(d, " GROUP BY ");
            d.inline_computed_columns(&grouping.group_by_list);
            d.inline_hints(&grouping.hint_list);
            write!(d, " AGGREGATES ");
            d.inline_computed_columns(&grouping.aggregate_list);
            d.clause(" HAVING ", grouping.having_expr.as_deref());
        }
        d.inline_hints(&self.hint_list);
    }
}

impl Dumper<'_> {
    fn clause(&mut self, prefix: &str, expr: Option<&Expr>) {
        if let Some(expr) = expr {
            write!(self, "{prefix}");
            expr.dump(self);
        }
    }

    fn call(
        &mut self,
        function: &Function,
        args: &[Expr],
        distinct: bool,
        mode: ErrorMode,
        ty: &Type,
    ) {
        write!(self, "{function}(");
        if mode == ErrorMode::SafeErrorMode {
            let space = text_if(distinct || !args.is_empty(), " ");
            write!(self, "{{SAFE_ERROR_MODE}}{space}");
        }
        write!(self, "{}", text_if(distinct, "DISTINCT "));
        self.comma_separated(args);
        write!(self, ") [{ty}]");
    }

    fn filter_and_null_handling(
        &mut self,
        where_expr: Option<&Expr>,
        null_handling: NullHandlingModifier,
    ) {
        self.clause(" WHERE ", where_expr);
        if let Some(label) = null_handling.label() {
            write!(self, " {label}");
        }
    }

    fn inline_computed_columns(&mut self, computed_columns: &[ComputedColumn]) {
        write!(self, "[");
        self.separated(computed_columns, ", ", |d, computed| {
            write!(d, "{} := ", column(&computed.column));
            computed.expr.dump(d);
        });
        write!(self, "]");
    }

    fn frame_boundary(&mut self, boundary: &WindowFrameExpr) {
        write!(self, "{}", boundary.boundary_type().label());
        self.clause(" ", boundary.offset());
    }
}
