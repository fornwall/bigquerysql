use super::*;
use crate::QueryParameters;
use crate::analyzer::CorrelationScope;

pub(super) struct BoundArguments {
    pub signature: TableValuedFunctionSignature,
    pub concrete: Vec<r::ConcreteTvfArgument>,
    pub arguments: Vec<r::TvfArgument>,
    pub implicit_index: Option<usize>,
}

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
            Err(Error::invalid_clause_argument(
                Some(argument.span),
                "Unexpected TVF argument type found, expecting literal, query parameter, or \
                 variable of type STRING",
            ))
        };
        let ast::TvfArgumentValue::Expr(expr) = &argument.value else {
            return unexpected_type();
        };
        let expr = expr.unparenthesized();
        let unexpected = |found: std::fmt::Arguments<'_>| {
            Err(Error::invalid_clause_argument(
                Some(expr.span()),
                format!("Unexpected TVF argument, {found}"),
            ))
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
            ) => Err(Error::parameter_not_allowed(
                Some(*span),
                "Positional parameters are not supported",
            )),
            // Resolving the parameter reports that the query takes none of its kind.
            (ast::Expr::NamedParameter { .. } | ast::Expr::PositionalParameter { .. }, _) => {
                Ok(None)
            }
            (ast::Expr::Path(path), _) => {
                let names = path.name_strs();
                let variable = match self.catalog.find_constant(&names) {
                    Ok((variable, consumed)) if consumed == names.len() => variable,
                    _ => return unexpected_type(),
                };
                let name = names.join(".");
                match variable.value() {
                    _ if *variable.ty() != Type::String => {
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

    pub(super) fn resolve_tvf_arguments(
        &mut self,
        tvf: &ast::Tvf,
        scope: &Scope,
        signature: &TableValuedFunctionSignature,
        sql_name: &str,
        is_catalog_function: bool,
        implicit_relation: Option<TvfArgumentResolution>,
    ) -> Result<BoundArguments> {
        if let Some(span) = tvf.args.iter().find_map(input_table_argument) {
            return Err(Error::invalid_clause_argument(
                Some(span),
                "INPUT TABLE arguments are not supported",
            ));
        }
        let names: Vec<_> = tvf.args.iter().map(tvf_argument_name).collect();
        let arity = names.len() + usize::from(implicit_relation.is_some());
        let implicit_index = implicit_relation
            .as_ref()
            .map(|_| pipe_input_slot(tvf, sql_name, signature, &names))
            .transpose()?;
        let declared = &signature.arguments[..];
        let slots = tvf_argument_slots(declared, &names, implicit_index);
        let mut resolutions = Vec::with_capacity(arity);
        let mut implicit_relation = implicit_relation;
        for (at, (argument, &slot)) in tvf.args.iter().zip(&slots).enumerate() {
            if Some(resolutions.len()) == implicit_index {
                resolutions.extend(implicit_relation.take());
            }
            if let Some(name) = names[at]
                && declared_tvf_slot(declared, name.name).is_none()
            {
                return Err(not_found_in_signature(sql_name, name));
            }
            let expected = declared.get(slot);
            resolutions.push(self.resolve_tvf_argument(argument, scope, expected, sql_name, slot)?);
        }
        resolutions.extend(implicit_relation);
        if arity_mismatch(signature, arity, implicit_index).is_none()
            && let Some(error) =
                misplaced_argument(&names).map(|misplaced| misplaced.error(sql_name))
        {
            return Err(error);
        }
        finish_resolving_descriptors(
            tvf,
            scope,
            declared,
            &slots,
            implicit_index,
            &mut resolutions,
        )?;
        let call = Call {
            tvf,
            signature,
            sql_name,
            is_catalog_function,
            argument_names: &names,
            implicit_index,
        };
        let resolutions = match_signature(&call, resolutions)?;
        let (concrete, arguments) = self.materialize_tvf_arguments(&call, resolutions)?;
        Ok(BoundArguments {
            signature: signature.clone(),
            concrete,
            arguments,
            implicit_index,
        })
    }
}

/// The argument in each slot of the signature, with the defaults of those the call leaves out.
fn match_signature(
    call: &Call<'_>,
    arguments: Vec<TvfArgumentResolution>,
) -> Result<Vec<TvfArgumentResolution>> {
    let declared = &call.signature.arguments;
    let slots = match arity_mismatch(call.signature, arguments.len(), call.implicit_index) {
        Some(reason) => Err(reason),
        None => bind_tvf_arguments(declared, call.argument_names, call.implicit_index),
    };
    let mut slots = slots
        .map_err(|reason| tvf_signature_error(call, &reason, &arguments))?
        .into_iter();
    let mut passed: Vec<_> = declared.iter().map(|_| None).collect();
    for (index, argument) in arguments.into_iter().enumerate() {
        let slot = call.implicit_index.filter(|implicit| *implicit == index);
        let slot = slot.or_else(|| slots.next()).expect("a slot per argument");
        passed[slot] = Some(argument);
    }
    if call.is_catalog_function {
        let any_named = call.argument_names.iter().any(Option::is_some);
        let end = declared
            .iter()
            .zip(&passed)
            .rposition(|(argument, passed)| {
                passed.is_some()
                    || argument.default_value.is_some()
                    || (argument.name.is_some() && any_named)
            });
        passed.truncate(end.map_or(0, |last| last + 1));
    }
    let filled = passed
        .into_iter()
        .zip(declared)
        .map(|(passed, argument)| match passed {
            Some(passed) => Ok(passed),
            None => default_argument(argument, call),
        })
        .collect::<Result<Vec<_>>>()?;
    check_arguments(call, &filled)?;
    Ok(filled)
}

fn default_argument(
    argument: &TableValuedFunctionArgument,
    call: &Call<'_>,
) -> Result<TvfArgumentResolution> {
    let is_catalog_function = call.is_catalog_function;
    let inferred_null = is_catalog_function
        && matches!(
            argument.kind,
            TableValuedFunctionArgumentKind::Scalar(_) | TableValuedFunctionArgumentKind::AnyScalar
        );
    match argument
        .default_value
        .as_ref()
        .or_else(|| inferred_null.then_some(&r::Value::Null))
    {
        Some(value) => {
            let ty = match argument.kind.scalar_type() {
                Some(ty) if value.has_type(ty) => ty.clone(),
                None if matches!(argument.kind, TableValuedFunctionArgumentKind::AnyScalar)
                    && matches!(value, r::Value::Null) =>
                {
                    Type::Int64
                }
                _ => {
                    return Err(Error::unsupported(
                        "catalog TVF default without a matching concrete scalar type",
                    ));
                }
            };
            let literal = r::Expr::Literal {
                value: value.clone(),
                ty,
                has_explicit_type: !is_catalog_function && argument.kind.scalar_type().is_some(),
                float_literal_id: r::FloatLiteralId::default(),
            };
            Ok(plain(r::TvfArgument::Expr(literal), call.tvf.span))
        }
        None if !is_catalog_function || argument.kind.is_relation() => {
            Ok(plain(r::TvfArgument::Omitted, call.tvf.span))
        }
        None => Err(Error::unsupported(
            "omitted non-scalar catalog TVF arguments",
        )),
    }
}

fn finish_resolving_descriptors(
    tvf: &ast::Tvf,
    scope: &Scope,
    declared: &[TableValuedFunctionArgument],
    slots: &[usize],
    implicit_index: Option<usize>,
    resolutions: &mut [TvfArgumentResolution],
) -> Result<()> {
    let position = |at: usize| at + usize::from(implicit_index.is_some_and(|index| index <= at));
    for (at, &slot) in slots.iter().enumerate() {
        let Some(TableValuedFunctionArgumentKind::AnyDescriptor {
            resolution_table_offset: Some(offset),
        }) = declared.get(slot).map(|argument| &argument.kind)
        else {
            continue;
        };
        let ast::TvfArgumentValue::Descriptor(source) = &tvf.args[at].value else {
            continue;
        };
        let offset = *offset;
        let table = if Some(offset) == implicit_index {
            Some(offset)
        } else {
            slots
                .iter()
                .position(|bound| *bound == offset)
                .map(position)
        };
        let Some(table) = table
            .map(|table| &resolutions[table])
            .filter(|table| table.is_descriptor_name_scope)
        else {
            return Err(Error::invalid_clause_argument(
                Some(tvf.args[at].span),
                format!("DESCRIPTOR specifies resolving names from non-table argument {offset}"),
            ));
        };
        let argument_scope = Scope {
            columns: Rc::clone(&table.relation_columns),
            correlated: Some(Rc::new(CorrelationScope::new(scope.clone()))),
            ..Scope::default()
        };
        let resolution = &mut resolutions[position(at)];
        let r::TvfArgument::Descriptor(descriptor) = &mut resolution.argument else {
            unreachable!("a descriptor slot resolved to a descriptor argument")
        };
        let mut columns = Vec::with_capacity(descriptor.descriptor_column_name_list.len());
        for (index, name) in descriptor.descriptor_column_name_list.iter().enumerate() {
            let span = source.columns[index].span;
            let found = argument_scope.lookup(name);
            match found {
                Lookup::FieldOf(column) => columns.push(column.clone()),
                Lookup::Ambiguous => {
                    return Err(Error::name_ambiguous(
                        Some(span),
                        format!(
                            "DESCRIPTOR specifies {name}, which is ambiguous in the table \
                             passed as argument {}",
                            offset + 1
                        ),
                    ));
                }
                _ => match found.column() {
                    Some(named) => columns.push(named.column.clone()),
                    None => {
                        return Err(Error::name_not_found(
                            Some(span),
                            format!(
                                "DESCRIPTOR specifies {name}, which does not exist in the table \
                                 passed as argument {}",
                                offset + 1
                            ),
                        ));
                    }
                },
            }
        }
        descriptor.descriptor_column_list = columns;
    }
    Ok(())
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
