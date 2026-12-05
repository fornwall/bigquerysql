use crate::analyzer::expr::suggestion::closest_name;
use crate::analyzer::scope::{FieldHit, value_table_field};
use crate::analyzer::{Analyzer, Lookup, MAX_EXPR_RESOLUTION_DEPTH, Scope, lookup_with_pseudo};
use crate::ast;
use crate::error::{Error, Result};
use crate::lexer::keyword::to_identifier_literal;
use crate::resolved as r;
use crate::types::Type;

impl Analyzer<'_> {
    pub(in crate::analyzer) fn column_ref(&self, column: &r::ResolvedColumn) -> r::Expr {
        r::Expr::ColumnRef {
            column: column.clone(),
            is_correlated: self.is_correlated_column(column),
        }
    }

    pub(in crate::analyzer) fn resolve_path(
        &mut self,
        path: &ast::PathExpression,
        scope: &Scope,
    ) -> Result<r::Expr> {
        let Some(first) = path.names.first() else {
            return Err(Error::unsupported(
                "an empty path expression (the grammar requires at least one name)",
            ));
        };
        if self.expr_context.is_graph_measure {
            return self.resolve_graph_measure_path(path, scope);
        }
        let first = &first.name;
        self.reject_with_expression_variable_here(first, path.names[0].span)?;
        let path_string = || path.to_sql();
        let by_alias = scope.select_alias(first);
        let alias_hit = matches!(
            by_alias,
            Lookup::ExplicitColumn(_) | Lookup::ImplicitColumn(_)
        );
        let range_var = match by_alias {
            Lookup::NotFound if scope.alias_error(first).is_none() => scope.range_var(first),
            _ => None,
        };
        if let Some(range_var) = range_var {
            self.refuse_an_enclosing_range_variable(range_var, path.names[0].span)?;
        }
        let (mut expr, consumed) = if let Some(range_var) = range_var
            && range_var.value_table
        {
            let value_table = &range_var.columns[0];
            if let Some(field) = path.names.get(1)
                && self.grouping_rewrite_of(&value_table.column).is_none()
                && matches!(
                    value_table_field(&range_var.columns, &field.name),
                    FieldHit::Ambiguous
                )
            {
                return Err(Error::name_ambiguous(
                    Some(field.span),
                    format!("Name {} is ambiguous inside {first}", field.name),
                ));
            }
            let column = value_table.column.clone();
            let (column, extra) = self.post_grouping(
                &column,
                &path.names[1..],
                || grouping_path_or_table_alias(path),
                path.span,
            )?;
            (self.column_ref(&column), 1 + extra)
        } else if let Some(range_var) = range_var {
            if range_var.pattern_variable && !self.pattern_variable_columns_are_reachable() {
                return Err(self.an_unreachable_pattern_variable(path.names[0].span));
            }
            let Some(field) = path.names.get(1) else {
                if range_var.pattern_variable {
                    return Err(Error::invalid_clause(
                        Some(path.names[0].span),
                        format!(
                            "Pattern variable {} cannot be used as a value table",
                            to_identifier_literal(first)
                        ),
                    ));
                }
                if self.range_variable_lost_to_any_grouping(range_var) {
                    return Err(self
                        .expr_context
                        .ungrouped_table_alias(first, path.names[0].span));
                }
                let (make_struct, _burned_column) =
                    self.make_struct_from_namelist(&range_var.columns);
                return Ok(make_struct);
            };
            match lookup_with_pseudo(&range_var.columns, &range_var.pseudo_columns, &field.name) {
                Lookup::ExplicitColumn(col) | Lookup::ImplicitColumn(col) => {
                    self.note_a_measures_column_access(
                        range_var.pattern_variable.then_some(first),
                        col,
                        path.names[0].span,
                    )?;
                    let (col, extra) =
                        self.post_grouping(col, &path.names[2..], path_string, path.names[0].span)?;
                    (self.column_ref(&col), 2 + extra)
                }
                Lookup::AccessError(_) | Lookup::FieldOf(_) => unreachable!(
                    "a range variable's own namelist holds neither an alias error nor a value \
                     table: only Scope::lookup_from_column consults either"
                ),
                Lookup::Ambiguous => {
                    return Err(Error::name_ambiguous(
                        Some(field.span),
                        format!("Name {} is ambiguous inside {first}", field.name),
                    ));
                }
                Lookup::NotFound => {
                    return Err(Error::name_not_found(
                        Some(field.span),
                        format!("Name {} not found inside {first}", field.name),
                    ));
                }
            }
        } else {
            match scope.lookup_unqualified(first) {
                Lookup::ExplicitColumn(col) | Lookup::ImplicitColumn(col) if alias_hit => {
                    self.validate_column_for_aggregate_or_analytic_support(
                        col,
                        first,
                        path.names[0].span,
                    )?;
                    if self.multi_level_argument_grouping().is_some() {
                        let (column, extra) =
                            self.post_grouping(col, &path.names[1..], path_string, path.span)?;
                        (self.column_ref(&column), 1 + extra)
                    } else {
                        (self.column_ref(col), 1)
                    }
                }
                Lookup::ExplicitColumn(col) | Lookup::ImplicitColumn(col) => {
                    self.note_a_measures_column_access(None, col, path.span)?;
                    let (col, extra) = self.post_grouping(
                        col,
                        &path.names[1..],
                        || grouping_path(path),
                        path.span,
                    )?;
                    (self.column_ref(&col), 1 + extra)
                }
                Lookup::FieldOf(column) => {
                    self.note_a_measures_column_access(None, column, path.span)?;
                    let (column, consumed) =
                        self.post_grouping(column, &path.names, || grouping_path(path), path.span)?;
                    (self.column_ref(&column), consumed)
                }
                Lookup::AccessError(message) => {
                    return Err(Error::invalid_clause(Some(path.names[0].span), message));
                }
                Lookup::Ambiguous => {
                    return Err(Error::name_ambiguous(
                        Some(path.span),
                        format!("Column name {} is ambiguous", to_identifier_literal(first)),
                    ));
                }
                Lookup::NotFound => {
                    match self.resolve_function_argument_ref(first, path.names[0].span) {
                        Some(argument) => (argument, 1),
                        None => match self.resolve_constant(path)? {
                            Some(resolved) => resolved,
                            None => {
                                let mut message =
                                    format!("Unrecognized name: {}", to_identifier_literal(first));
                                if let Some(suggestion) = suggest_name(scope, first) {
                                    message.push_str(&format!("; Did you mean {suggestion}?"));
                                }
                                return Err(Error::name_not_found(Some(path.span), message));
                            }
                        },
                    }
                }
            }
        };
        expr = self.horizontal_aggregate_column(expr, path.span)?;
        let tail = &path.names[consumed..];
        if self.expr_depth + tail.len() >= MAX_EXPR_RESOLUTION_DEPTH || !self.stack.has_room() {
            return Err(crate::stack::out_of_stack_space_resolving());
        }
        for name in tail {
            expr = self.resolve_field_access(expr, name)?;
        }
        self.post_grouping_argument(expr, path)
    }

    fn resolve_graph_measure_path(
        &self,
        path: &ast::PathExpression,
        scope: &Scope,
    ) -> Result<r::Expr> {
        if path.names.len() != 1 {
            return Err(Error::unsupported(
                "qualified or nested paths in a graph measure",
            ));
        }
        let first = &path.names[0];
        let context = self.graph_measure.as_ref().expect("measure context");
        let property = context
            .properties
            .iter()
            .find(|property| property.name.eq_ignore_ascii_case(&first.name));
        match scope.lookup_unqualified(&first.name) {
            Lookup::ExplicitColumn(_) | Lookup::ImplicitColumn(_) | Lookup::FieldOf(_) => {
                match property {
                    Some(property) if property.same_name_column => {}
                    Some(_) => {
                        return Err(Error::name_ambiguous(
                            Some(path.span),
                            format!(
                                "Name {} is ambiguous because it exists as both a column and a graph property",
                                path.to_sql()
                            ),
                        ));
                    }
                    None => {
                        return Err(Error::invalid_clause_argument(
                            Some(path.span),
                            "Columns are not supported in graph measure property expressions",
                        ));
                    }
                }
            }
            Lookup::NotFound => {
                if scope.range_var(&first.name).is_some() {
                    return Err(Error::unsupported(
                        "qualified source columns in a graph measure",
                    ));
                }
            }
            Lookup::Ambiguous | Lookup::AccessError(_) => {
                return Err(Error::unsupported(
                    "ambiguous source names in a graph measure",
                ));
            }
        }
        let expr = match self.resolve_constant(path)? {
            Some((resolved, _)) => resolved,
            None => match property {
                Some(property) => r::Expr::CatalogColumnRef {
                    name: first.name.as_str().into(),
                    ty: property.ty.clone(),
                },
                None if context
                    .measure_names
                    .iter()
                    .any(|name| name.eq_ignore_ascii_case(&first.name)) =>
                {
                    return Err(Error::unsupported(
                        "derived graph measures referencing other measures",
                    ));
                }
                None => {
                    return Err(Error::name_not_found(
                        Some(path.span),
                        format!("Unrecognized name: {}", to_identifier_literal(&first.name)),
                    ));
                }
            },
        };
        if self.expr_depth >= MAX_EXPR_RESOLUTION_DEPTH || !self.stack.has_room() {
            return Err(crate::stack::out_of_stack_space_resolving());
        }
        Ok(expr)
    }

    pub(super) fn resolve_field_access(
        &self,
        base: r::Expr,
        field: &ast::Identifier,
    ) -> Result<r::Expr> {
        if matches!(base.ty(), Type::GraphElement(_)) {
            self.resolve_graph_element_property_access(base, field)
        } else {
            get_struct_field(base, field)
        }
    }

    fn reject_with_expression_variable_here(&self, name: &str, at: crate::Span) -> Result<()> {
        let forbidden = &self.with_expression_columns
            [..self.expr_context.with_expression_columns_forbidden_below];
        let Some(introduced) = forbidden
            .iter()
            .find(|entry| entry.name.eq_ignore_ascii_case(name))
        else {
            return Ok(());
        };
        Err(Error::invalid_clause(
            Some(at),
            format!(
                "Column '{}' is introduced by WITH. {}",
                introduced.name,
                super::with_expression::AGGREGATE_OR_ANALYTIC_ARGUMENT,
            ),
        ))
    }

    fn resolve_function_argument_ref(&self, name: &str, at: crate::Span) -> Option<r::Expr> {
        let (name, ty, argument_kind) =
            crate::analyzer::create_function::scalar_argument(&self.function_arguments, name)?;
        Some(r::Expr::ArgumentRef {
            name: name.to_string(),
            ty: ty.clone(),
            argument_kind,
            parse_location: (argument_kind == r::ArgumentKind::Aggregate).then_some(at),
        })
    }

    fn resolve_constant(&self, path: &ast::PathExpression) -> Result<Option<(r::Expr, usize)>> {
        let names = crate::analyzer::name_strs(path);
        let Some((constant, consumed)) =
            crate::analyzer::catalog_hit(self.catalog.find_constant(&names), Some(path.span))?
        else {
            return Ok(None);
        };
        if consumed == 0 || consumed > names.len() {
            return Err(Error::catalog_failure(
                Some(path.span),
                format!(
                    "catalog resolved constant {} consuming {consumed} of {} name(s)",
                    constant.full_name(),
                    names.len(),
                ),
            ));
        }
        let ty = constant.ty().clone();
        Ok(Some((r::Expr::Constant { constant, ty }, consumed)))
    }
}

fn grouping_path_or_table_alias(path: &ast::PathExpression) -> String {
    if path.names.len() == 1 {
        return format!("table alias {}", to_identifier_literal(&path.names[0].name));
    }
    grouping_path(path)
}

fn grouping_path(path: &ast::PathExpression) -> String {
    if path.names.len() == 1 {
        format!("column {}", to_identifier_literal(&path.names[0].name))
    } else {
        path.to_sql()
    }
}

pub(in crate::analyzer) fn get_struct_field(
    base: r::Expr,
    field: &ast::Identifier,
) -> Result<r::Expr> {
    if *base.ty() == Type::Json {
        return Ok(r::Expr::GetJsonField {
            expr: Box::new(base),
            field_name: field.name.clone(),
            ty: Type::Json,
        });
    }
    if let Type::Proto(proto) = base.ty().clone() {
        return super::proto::get_proto_field(base, &proto, field);
    }
    if let r::Expr::Parameter {
        binding,
        declaration: r::ParameterDeclaration::UndeclaredUntyped(_),
        ..
    } = &base
    {
        return Err(Error::type_mismatch(
            Some(field.span),
            format!(
                "Cannot access field {} on parameter {} whose type is unknown",
                field.name,
                match binding {
                    r::ParameterBinding::Name(name) => name.clone(),
                    r::ParameterBinding::Position(position) => format!("#{position}"),
                },
            ),
        ));
    }
    let Type::Struct(struct_fields) = base.ty().clone() else {
        return Err(Error::type_mismatch(
            Some(field.span),
            format!(
                "Cannot access field {} on a value with type {}",
                field.name,
                base.ty().short_type_name()
            ),
        ));
    };
    let mut found: Option<usize> = None;
    for (i, f) in struct_fields.iter().enumerate() {
        if f.name
            .as_deref()
            .is_some_and(|n| n.eq_ignore_ascii_case(&field.name))
        {
            if found.is_some() {
                return Err(Error::name_ambiguous(
                    Some(field.span),
                    format!(
                        "Struct field name {} is ambiguous",
                        to_identifier_literal(&field.name)
                    ),
                ));
            }
            found = Some(i);
        }
    }
    match found {
        Some(idx) => Ok(r::Expr::GetStructField {
            ty: struct_fields[idx].ty.clone(),
            expr: Box::new(base),
            field_idx: idx,
            field_expr_is_positional: false,
        }),
        None => {
            let mut message = format!(
                "Field name {} does not exist in {}",
                to_identifier_literal(&field.name),
                base.ty().short_type_name()
            );
            let names = struct_fields
                .iter()
                .map(|f| f.name.as_deref().unwrap_or_default());
            if let Some(suggestion) = closest_name(&field.name, names) {
                message.push_str(&format!("; Did you mean {suggestion}?"));
            }
            Err(Error::name_not_found(Some(field.span), message))
        }
    }
}

fn suggest_name(scope: &Scope, mistyped_name: &str) -> Option<String> {
    let names = scope
        .range_vars
        .iter()
        .map(|rv| rv.name.as_str())
        .chain(scope.columns.iter().map(|c| &*c.name))
        .chain(scope.select_aliases.iter().map(|c| &*c.name))
        .filter(|name| scope.expression_binding(name).is_none())
        .chain(
            scope
                .expression_bindings
                .values()
                .map(|binding| &*binding.name),
        )
        .chain(scope.pseudo_columns.iter().map(|c| &*c.name));
    closest_name(mistyped_name, names)
}

pub(in crate::analyzer) fn implicit_field_name(expr: &ast::Expr) -> Option<String> {
    match expr.unparenthesized() {
        ast::Expr::Path(p) => p.names.last().map(|n| n.name.clone()),
        ast::Expr::DotIdentifier { name, .. } => Some(name.name.clone()),
        _ => None,
    }
}
