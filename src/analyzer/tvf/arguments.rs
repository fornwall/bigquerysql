use super::*;
use crate::catalog::TableValuedFunctionArgument;

pub(super) struct BoundArguments {
    pub signature: TableValuedFunctionSignature,
    pub concrete: Vec<r::ConcreteTvfArgument>,
    pub arguments: Vec<r::TvfArgument>,
    pub implicit_index: Option<usize>,
}

impl Analyzer<'_> {
    pub(super) fn resolve_tvf_arguments(
        &mut self,
        tvf: &ast::Tvf,
        scope: &Scope,
        signature: &TableValuedFunctionSignature,
        sql_name: &str,
        builtin: Option<r::BuiltinTableValuedFunction>,
        implicit_relation: Option<TvfArgumentResolution>,
    ) -> Result<BoundArguments> {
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
            let mut resolution = self.resolve_tvf_argument(
                argument,
                scope,
                expected.map_or(ArgumentSlot::Scalar, |argument| {
                    ArgumentSlot::of(&argument.kind)
                }),
                sql_name,
                slot,
                expected.and_then(|argument| argument.name.as_deref()),
            )?;
            resolution.span = Some(argument_span(argument));
            if at == 0 && builtin == Some(r::BuiltinTableValuedFunction::ExternalQuery) {
                builtins::check_connection_argument(argument, &resolution.argument)?;
            }
            resolutions.push(resolution);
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
            is_catalog_function: builtin.is_none(),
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
pub(super) fn match_signature(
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
            None => default_argument(argument, call.is_catalog_function),
        })
        .collect::<Result<Vec<_>>>()?;
    check_arguments(call, &filled)?;
    Ok(filled)
}

fn default_argument(
    argument: &TableValuedFunctionArgument,
    is_catalog_function: bool,
) -> Result<TvfArgumentResolution> {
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
            Ok(plain(r::TvfArgument::Expr(r::Expr::Literal {
                value: value.clone(),
                ty,
                has_explicit_type: !is_catalog_function && argument.kind.scalar_type().is_some(),
                float_literal_id: r::FloatLiteralId::default(),
            })))
        }
        None if !is_catalog_function || argument.kind.is_relation() => {
            Ok(plain(r::TvfArgument::Omitted))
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
            columns: Rc::new(NameList::new(table.relation_columns.clone())),
            ..Scope::default()
        }
        .correlated_by(Some(Rc::new(
            crate::analyzer::scope::CorrelationScope::new(scope.clone()),
        )));
        let resolution = &mut resolutions[position(at)];
        let r::TvfArgument::Descriptor(descriptor) = &mut resolution.argument else {
            unreachable!("a descriptor slot resolved to a descriptor argument")
        };
        let mut columns = Vec::with_capacity(descriptor.descriptor_column_name_list.len());
        for (index, name) in descriptor.descriptor_column_name_list.iter().enumerate() {
            let span = source.columns[index].span;
            match argument_scope.lookup_unqualified(name) {
                Lookup::ExplicitColumn(column)
                | Lookup::ImplicitColumn(column)
                | Lookup::FieldOf(column) => columns.push(column.clone()),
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
                Lookup::NotFound | Lookup::AccessError(_) => {
                    return Err(Error::name_not_found(
                        Some(span),
                        format!(
                            "DESCRIPTOR specifies {name}, which does not exist in the table \
                             passed as argument {}",
                            offset + 1
                        ),
                    ));
                }
            }
        }
        descriptor.descriptor_column_list = columns;
    }
    Ok(())
}
