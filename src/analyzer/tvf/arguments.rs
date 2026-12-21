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
        signatures: &[TableValuedFunctionSignature],
        sql_name: &str,
        builtin: Option<r::BuiltinTableValuedFunction>,
        implicit_relation: Option<TvfArgumentResolution>,
    ) -> Result<BoundArguments> {
        let names: Vec<_> = tvf.args.iter().map(written_argument_name).collect();
        let arity = names.len() + usize::from(implicit_relation.is_some());
        let slot_signature =
            slot_signature(signatures, arity, &names, implicit_relation.is_some())?;
        let implicit_index = implicit_relation
            .as_ref()
            .map(|_| pipe_input_slot(tvf, sql_name, slot_signature, signatures, &names))
            .transpose()?;
        let declared = slot_signature.map_or(&[][..], |signature| &signature.arguments);
        let slots = tvf_argument_slots(declared, &names, implicit_index);
        let mut resolutions = Vec::with_capacity(arity);
        let mut implicit_relation = implicit_relation;
        for (at, (argument, &slot)) in tvf.args.iter().zip(&slots).enumerate() {
            if Some(resolutions.len()) == implicit_index {
                resolutions.extend(implicit_relation.take());
            }
            if let Some(name) = names[at]
                && signatures
                    .iter()
                    .all(|signature| declared_tvf_slot(&signature.arguments, name.name).is_none())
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
            resolution.span = Some(argument.span);
            if at == 0 && builtin == Some(r::BuiltinTableValuedFunction::ExternalQuery) {
                builtins::check_connection_argument(argument, &resolution.argument)?;
            }
            resolutions.push(resolution);
        }
        resolutions.extend(implicit_relation);
        if signatures
            .iter()
            .any(|signature| arity_mismatch(signature, arity, implicit_index).is_none())
            && let Some(error) = duplicate_or_trailing_positional(sql_name, &names)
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
            sql_name,
            is_catalog_function: builtin.is_none(),
            argument_names: &names,
            implicit_index,
        };
        let (signature, resolutions) = match_signatures(&call, signatures, resolutions)?;
        let (concrete, arguments) = self.materialize_tvf_arguments(tvf, signature, resolutions)?;
        Ok(BoundArguments {
            signature: signature.clone(),
            concrete,
            arguments,
            implicit_index,
        })
    }
}

/// What fills a signature's slot: an argument of the call, by its index, or the default value.
enum SlotArgument {
    Passed(usize),
    Default(TvfArgumentResolution),
}

fn slot_arguments<'a>(
    slots: &'a [SlotArgument],
    resolutions: &'a [TvfArgumentResolution],
) -> Vec<&'a TvfArgumentResolution> {
    slots
        .iter()
        .map(|slot| match slot {
            SlotArgument::Passed(index) => &resolutions[*index],
            SlotArgument::Default(default) => default,
        })
        .collect()
}

pub(super) fn match_signatures<'s>(
    call: &Call<'_>,
    signatures: &'s [TableValuedFunctionSignature],
    resolutions: Vec<TvfArgumentResolution>,
) -> Result<(&'s TableValuedFunctionSignature, Vec<TvfArgumentResolution>)> {
    let mut matched: Option<(TvfMatchCost, &'s TableValuedFunctionSignature, Vec<_>)> = None;
    let mut mismatches = Vec::with_capacity(signatures.len());
    let mut listed = None;
    for signature in signatures {
        let filled = match fill_slots(signature, call, resolutions.len())? {
            Ok(filled) => filled,
            Err(mismatch) => {
                mismatches.push(mismatch);
                continue;
            }
        };
        match match_tvf_signature(signature, &slot_arguments(&filled, &resolutions))? {
            Ok(cost) => {
                if matched.as_ref().is_none_or(|(best, ..)| cost < *best) {
                    matched = Some((cost, signature, filled));
                }
            }
            Err(mismatch) => {
                mismatches.push(mismatch);
                listed = Some(filled);
            }
        }
    }
    let Some((_, signature, filled)) = matched else {
        let listed = match &listed {
            Some(filled) => slot_arguments(filled, &resolutions),
            None => resolutions.iter().collect(),
        };
        return Err(tvf_signature_error(call, signatures, &mismatches, &listed));
    };
    let mut passed: Vec<_> = resolutions.into_iter().map(Some).collect();
    let filled = filled
        .into_iter()
        .map(|slot| match slot {
            SlotArgument::Passed(index) => passed[index]
                .take()
                .expect("a binding fills each slot from a distinct argument"),
            SlotArgument::Default(default) => default,
        })
        .collect();
    Ok((signature, filled))
}

fn fill_slots(
    signature: &TableValuedFunctionSignature,
    call: &Call<'_>,
    found: usize,
) -> Result<std::result::Result<Vec<SlotArgument>, SignatureMismatch>> {
    let arguments = &signature.arguments;
    if let Some(mismatch) = arity_mismatch(signature, found, call.implicit_index) {
        return Ok(Err(mismatch));
    }
    let slots = match bind_tvf_arguments(arguments, call.argument_names, call.implicit_index) {
        Ok(slots) => slots,
        Err(reason) => return Ok(Err(SignatureMismatch::Signature(reason))),
    };
    let source = |slot: usize| {
        if Some(slot) == call.implicit_index {
            return Some(slot);
        }
        let at = slots.iter().position(|bound| *bound == slot)?;
        Some(at + usize::from(call.implicit_index.is_some_and(|index| index <= at)))
    };
    let any_named = call.argument_names.iter().any(Option::is_some);
    let end = if call.is_catalog_function {
        arguments
            .iter()
            .enumerate()
            .rposition(|(slot, argument)| {
                source(slot).is_some()
                    || argument.default_value.is_some()
                    || (argument.name.is_some() && any_named)
            })
            .map_or(0, |last| last + 1)
    } else {
        arguments.len()
    };
    let mut filled = Vec::with_capacity(end);
    for (slot, argument) in arguments.iter().enumerate().take(end) {
        filled.push(match source(slot) {
            Some(index) => SlotArgument::Passed(index),
            None => SlotArgument::Default(default_argument(argument, call.is_catalog_function)?),
        });
    }
    Ok(Ok(filled))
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

fn slot_signature<'s>(
    signatures: &'s [TableValuedFunctionSignature],
    arity: usize,
    names: &[Option<WrittenName<'_>>],
    has_implicit_relation: bool,
) -> Result<Option<&'s TableValuedFunctionSignature>> {
    if let [only] = signatures {
        return Ok(Some(only));
    }
    let mut candidates: Vec<_> = signatures
        .iter()
        .filter(|signature| signature.arguments.len() == arity)
        .collect();
    if candidates.len() > 1 && names.iter().any(Option::is_some) {
        let compatible: Vec<_> = candidates
            .iter()
            .copied()
            .filter(|signature| {
                names.iter().flatten().all(|entry| {
                    declared_tvf_slot(&signature.arguments, entry.name)
                        .is_some_and(|slot| !signature.arguments[slot].positional_only)
                })
            })
            .collect();
        if !compatible.is_empty() {
            candidates = compatible;
        }
        let mut bound = candidates.iter().filter_map(|signature| {
            let implicit = has_implicit_relation
                .then(|| signature.first_relation_argument())
                .flatten();
            let kinds: Vec<_> = slots_by_name(signature, names, implicit)?
                .into_iter()
                .map(|slot| ArgumentSlot::of(&signature.arguments[slot].kind))
                .collect();
            Some((*signature, implicit, kinds))
        });
        if let Some((preferred, implicit, kinds)) = bound.next() {
            if bound.any(|(_, other_implicit, other_kinds)| {
                (other_implicit, &other_kinds) != (implicit, &kinds)
            }) {
                return Err(Error::unsupported(
                    "a TVF whose overloads disagree on what kind of thing a named argument takes",
                ));
            }
            candidates = vec![preferred];
        }
        candidates.truncate(1);
    }
    for index in 0..arity {
        let mut kinds = candidates
            .iter()
            .filter_map(|signature| signature.arguments.get(index))
            .map(|argument| ArgumentSlot::of(&argument.kind));
        if let Some(first) = kinds.next()
            && kinds.any(|kind| kind != first)
        {
            return Err(Error::unsupported(
                "a table-valued function whose signatures disagree on whether an argument \
                 is a table, a model, a connection, a descriptor or a scalar",
            ));
        }
    }
    Ok(candidates.first().copied())
}

fn slots_by_name(
    signature: &TableValuedFunctionSignature,
    names: &[Option<WrittenName<'_>>],
    implicit_index: Option<usize>,
) -> Option<Vec<usize>> {
    let arguments = &signature.arguments;
    if names.len() + usize::from(implicit_index.is_some()) != arguments.len()
        || misplaced_argument(names).is_some()
        || names
            .iter()
            .flatten()
            .any(|entry| declared_tvf_slot(arguments, entry.name).is_none())
    {
        return None;
    }
    let slots = tvf_argument_slots(arguments, names, implicit_index);
    slots
        .iter()
        .enumerate()
        .all(|(at, slot)| Some(*slot) != implicit_index && !slots[..at].contains(slot))
        .then_some(slots)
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
        let Some(names) = table.and_then(|table| {
            let resolution = &resolutions[table];
            resolution
                .is_descriptor_name_scope
                .then(|| resolution.relation_names.clone())
                .flatten()
        }) else {
            return Err(Error::invalid_clause_argument(
                Some(tvf.args[at].span),
                format!("DESCRIPTOR specifies resolving names from non-table argument {offset}"),
            ));
        };
        let argument_scope = Scope {
            columns: Rc::new(NameList::new(names)),
            ..Scope::empty()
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
            let span = source.columns.columns[index].span;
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
