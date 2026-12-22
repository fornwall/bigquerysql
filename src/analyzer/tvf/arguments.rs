use super::*;
use crate::QueryParameters;

impl Analyzer<'_> {
    /// Checks the first argument of `EXTERNAL_QUERY` and `GRAPH_EXPAND`, which must be a STRING
    /// literal, query parameter or variable, before any argument is resolved. Returns the value
    /// of a literal, and of a variable whose value analysis knows.
    pub(super) fn constant_string_argument<'t>(
        &self,
        tvf: &'t ast::Tvf,
    ) -> Result<Option<Cow<'t, str>>> {
        let Some(argument) = tvf.args.first() else {
            return Ok(None);
        };
        let unexpected_type = || {
            Err(invalid!(
                argument.span,
                "Unexpected TVF argument type found, expecting literal, query parameter, or \
                 variable of type STRING"
            ))
        };
        let ast::TvfArgumentValue::Expr(expr) = &argument.value else {
            return unexpected_type();
        };
        let expr = expr.unparenthesized();
        let unexpected = |found: std::fmt::Arguments<'_>| {
            Err(invalid!(expr.span(), "Unexpected TVF argument, {found}"))
        };
        let parameter = |name: std::fmt::Arguments<'_>, declared: Option<&Type>| match declared {
            Some(Type::String) => Ok(None),
            Some(_) => unexpected(format_args!(
                "query parameter `{name}` should be of type STRING"
            )),
            None => unexpected(format_args!("query parameter `{name}` not found")),
        };
        match (expr, self.analyze_options.query_parameters()) {
            (ast::Expr::StringLiteral { value, .. }, _) => Ok(Some(value.into())),
            (
                ast::Expr::NamedParameter { name, .. },
                QueryParameters::Named(declared) | QueryParameters::UndeclaredNamed(declared),
            ) => parameter(format_args!("{}", name.name), declared.get(&name.name)),
            (
                ast::Expr::PositionalParameter { position, .. },
                QueryParameters::Positional(declared),
            ) => parameter(
                format_args!("#{position}"),
                declared.get((*position as usize).wrapping_sub(1)),
            ),
            (
                ast::Expr::PositionalParameter { span, .. },
                QueryParameters::UndeclaredPositional,
            ) => Err(invalid!(*span, "Positional parameters are not supported")),
            // Resolving the parameter reports that the query takes none of its kind.
            (ast::Expr::NamedParameter { .. } | ast::Expr::PositionalParameter { .. }, _) => {
                Ok(None)
            }
            (ast::Expr::Path(path), _) if let [name] = &path.names[..] => {
                let name = &name.name;
                let Ok(variable) = self.catalog.find_constant(name) else {
                    return unexpected_type();
                };
                match &variable.value {
                    _ if variable.ty != Type::String => {
                        unexpected(format_args!("variable `{name}` should be of type STRING"))
                    }
                    Some(r::Value::Null) => {
                        unexpected(format_args!("variable `{name}` value should be non-NULL"))
                    }
                    Some(r::Value::String(value)) => Ok(Some(value.clone().into())),
                    _ => Ok(None),
                }
            }
            _ => unexpected_type(),
        }
    }

    /// Resolves the arguments of a call and matches them to those that its function declares.
    /// The table `input` comes from a pipe or graph `CALL`.
    pub(super) fn resolve_tvf_arguments(
        &mut self,
        tvf: &ast::Tvf,
        scope: &Scope,
        declared: &[TableValuedFunctionArgument],
        sql_name: &str,
        mut input: Option<(r::Scan, SharedNames)>,
    ) -> Result<Vec<r::TvfArgument>> {
        if let Some(span) = tvf.args.iter().find_map(input_table_argument) {
            reject!(span, "INPUT TABLE arguments are not supported");
        }
        let mut names: Vec<_> = tvf.args.iter().map(tvf_argument_name).collect();
        let input_slot = match input {
            Some(_) => Some(pipe_input_slot(tvf, sql_name, declared, &names)?),
            None => None,
        };
        if let Some(slot) = input_slot {
            names.insert(slot, None);
        }
        let mut written = tvf.args.iter();
        let mut passed = Vec::with_capacity(names.len());
        for (name, slot) in names.iter().zip(tvf_argument_slots(declared, &names)) {
            if let Some((scan, columns)) = input.take_if(|_| Some(slot) == input_slot) {
                passed.push(PassedArgument {
                    value: PassedValue::Relation(scan, columns),
                    span: tvf.span,
                });
                continue;
            }
            if let Some(name) = name
                && declared_tvf_slot(declared, name.name).is_none()
            {
                return Err(not_found_in_signature(sql_name, *name));
            }
            let argument = written.next().expect("a name for each argument");
            let expected = declared.get(slot);
            passed.push(self.resolve_tvf_argument(argument, scope, expected, sql_name, slot)?);
        }
        if arity_mismatch(declared, names.len(), input_slot).is_none()
            && let Some(misplaced) = misplaced_argument(&names)
        {
            return Err(misplaced.error(sql_name));
        }
        let call = Call {
            tvf,
            declared,
            sql_name,
            names: &names,
            input_slot,
        };
        let filled = match_signature(&call, passed)?;
        let matches = check_arguments(&call, &filled)?;
        let mut arguments = Vec::with_capacity(filled.len());
        for ((argument, expected), matches) in filled.into_iter().zip(declared).zip(matches) {
            arguments.push(self.fit_tvf_argument(argument, expected, matches)?);
        }
        Ok(arguments)
    }
}

/// The argument in each slot of the signature, with the defaults of those the call leaves out.
fn match_signature(call: &Call<'_>, arguments: Vec<PassedArgument>) -> Result<Vec<PassedArgument>> {
    let slots = match arity_mismatch(call.declared, arguments.len(), call.input_slot) {
        Some(reason) => Err(reason),
        None => bind_tvf_arguments(call.declared, call.names),
    };
    let slots = slots.map_err(|reason| tvf_signature_error(call, &reason, &arguments))?;
    let default = |argument: &TableValuedFunctionArgument| PassedArgument {
        value: match &argument.default_value {
            Some(value) => {
                let declared = argument.kind.scalar_type();
                let ty = declared.unwrap_or(&Type::Int64).clone();
                let literal = r::Expr::literal_with(value.clone(), ty, declared.is_some());
                PassedValue::Expr(literal)
            }
            None => PassedValue::Omitted,
        },
        span: call.tvf.span,
    };
    let mut filled: Vec<_> = call.declared.iter().map(default).collect();
    for (slot, argument) in slots.into_iter().zip(arguments) {
        filled[slot] = argument;
    }
    Ok(filled)
}

/// Where the argument, or the value it names, is `INPUT TABLE`.
fn input_table_argument(argument: &ast::TvfArgument) -> Option<Span> {
    match &argument.value {
        ast::TvfArgumentValue::Expr(expr) => match named_argument_value(expr) {
            ast::Expr::InputTableArgument { span } => Some(*span),
            _ => None,
        },
        _ => None,
    }
}
