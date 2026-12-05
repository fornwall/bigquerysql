use crate::function::{BuiltinFunction, Function};
use crate::resolved as r;
use std::borrow::Cow;

pub(crate) fn folded_constant(expr: &r::Expr) -> Option<Cow<'_, r::Value>> {
    folded_constant_impl(expr, None)
}

pub(crate) fn folded_constant_with_parameters<'a>(
    expr: &'a r::Expr,
    options: &'a crate::AnalyzeOptions,
) -> Option<Cow<'a, r::Value>> {
    folded_constant_impl(expr, Some(options))
}

fn folded_constant_impl<'a>(
    expr: &'a r::Expr,
    options: Option<&'a crate::AnalyzeOptions>,
) -> Option<Cow<'a, r::Value>> {
    match expr {
        r::Expr::Literal { value, .. } => Some(Cow::Borrowed(value)),
        r::Expr::Constant { constant, .. } => constant.value().map(Cow::Borrowed),
        r::Expr::Parameter { binding, .. } => {
            options?.query_parameter_value(binding).map(Cow::Borrowed)
        }
        r::Expr::MakeStruct { fields, .. } => fields
            .iter()
            .map(|field| folded_constant_impl(field, options).map(Cow::into_owned))
            .collect::<Option<Vec<_>>>()
            .map(r::Value::Struct)
            .map(Cow::Owned),
        r::Expr::FunctionCall {
            function: Function::Builtin(BuiltinFunction::InternalMakeArray),
            args,
            ..
        } => args
            .iter()
            .map(|element| folded_constant_impl(element, options).map(Cow::into_owned))
            .collect::<Option<Vec<_>>>()
            .map(r::Value::Array)
            .map(Cow::Owned),
        r::Expr::FunctionCall {
            function:
                Function::Builtin(
                    function @ (BuiltinFunction::InternalArrayAtOffset
                    | BuiltinFunction::InternalArrayAtOrdinal
                    | BuiltinFunction::InternalSafeArrayAtOffset
                    | BuiltinFunction::InternalSafeArrayAtOrdinal),
                ),
            args,
            ..
        } => {
            let [array, index] = args.as_slice() else {
                return None;
            };
            folded_array_element(
                *function,
                folded_constant_impl(array, options)?,
                folded_constant_impl(index, options)?.as_ref(),
            )
        }
        r::Expr::GetStructField {
            expr, field_idx, ..
        } => match folded_constant_impl(expr, options)? {
            Cow::Borrowed(r::Value::Struct(fields)) => fields.get(*field_idx).map(Cow::Borrowed),
            Cow::Owned(r::Value::Struct(fields)) => {
                fields.into_iter().nth(*field_idx).map(Cow::Owned)
            }
            value if matches!(*value, r::Value::Null) => Some(value),
            _ => None,
        },
        r::Expr::Cast {
            expr: operand,
            format: None,
            ..
        } => {
            folded_constant_impl(operand, options).filter(|value| matches!(**value, r::Value::Null))
        }
        r::Expr::FunctionCall {
            function: Function::Builtin(BuiltinFunction::Nullif),
            args,
            collation_list,
            ..
        } if collation_list.operation().is_none() => {
            let [first, second] = args.as_slice() else {
                return None;
            };
            if !value_equality_is_sql_equality(first.ty()) {
                return None;
            }
            let first = folded_constant_impl(first, options)?;
            let second = folded_constant_impl(second, options)?;
            Some(if first == second {
                Cow::Owned(r::Value::Null)
            } else {
                first
            })
        }
        r::Expr::FunctionCall {
            function: Function::Builtin(BuiltinFunction::Coalesce | BuiltinFunction::Ifnull),
            args,
            ..
        } => {
            for argument in args {
                let value = folded_constant_impl(argument, options)?;
                if !matches!(*value, r::Value::Null) {
                    return Some(value);
                }
            }
            Some(Cow::Owned(r::Value::Null))
        }
        r::Expr::FunctionCall {
            function: Function::Builtin(BuiltinFunction::If),
            args,
            ..
        } => {
            let [condition, when_true, when_false] = args.as_slice() else {
                return None;
            };
            let selected = match *folded_constant_impl(condition, options)? {
                r::Value::Bool(true) => when_true,
                r::Value::Bool(false) | r::Value::Null => when_false,
                _ => return None,
            };
            folded_constant_impl(selected, options)
        }
        r::Expr::FunctionCall {
            function: Function::Builtin(BuiltinFunction::InternalCaseNoValue),
            args,
            ..
        } => {
            let (otherwise, branches) = args.split_last()?;
            let (pairs, remainder) = branches.as_chunks::<2>();
            if !remainder.is_empty() {
                return None;
            }
            for [condition, value] in pairs {
                match *folded_constant_impl(condition, options)? {
                    r::Value::Bool(true) => return folded_constant_impl(value, options),
                    r::Value::Bool(false) | r::Value::Null => {}
                    _ => return None,
                }
            }
            folded_constant_impl(otherwise, options)
        }
        r::Expr::FunctionCall {
            function: Function::Builtin(BuiltinFunction::InternalCaseWithValue),
            args,
            collation_list,
            ..
        } if collation_list.operation().is_none() => {
            let (base, args) = args.split_first()?;
            if !value_equality_is_sql_equality(base.ty()) {
                return None;
            }
            let base = folded_constant_impl(base, options)?;
            let (otherwise, branches) = args.split_last()?;
            let (pairs, remainder) = branches.as_chunks::<2>();
            if !remainder.is_empty() {
                return None;
            }
            for [when, value] in pairs {
                let when = folded_constant_impl(when, options)?;
                if !matches!(*base, r::Value::Null)
                    && !matches!(*when, r::Value::Null)
                    && base == when
                {
                    return folded_constant_impl(value, options);
                }
            }
            folded_constant_impl(otherwise, options)
        }
        r::Expr::FunctionCall {
            function:
                Function::Builtin(
                    function @ (BuiltinFunction::Trim
                    | BuiltinFunction::Ltrim
                    | BuiltinFunction::Rtrim),
                ),
            args,
            ..
        } => {
            let values = folded_arguments(args, options)?;
            folded_trim(*function, &values).map(Cow::Owned)
        }
        r::Expr::FunctionCall {
            function:
                Function::Builtin(function @ (BuiltinFunction::Lower | BuiltinFunction::Upper)),
            args,
            ..
        } => {
            let [argument] = args.as_slice() else {
                return None;
            };
            let value = folded_constant_impl(argument, options)?;
            let upper = *function == BuiltinFunction::Upper;
            match value.as_ref() {
                r::Value::Null => Some(value),
                r::Value::String(text) => Some(Cow::Owned(r::Value::String(
                    crate::encoding::text::case_map_str(text, upper),
                ))),
                r::Value::Bytes(bytes) => Some(Cow::Owned(r::Value::Bytes(
                    crate::encoding::text::case_map_bytes(bytes, upper),
                ))),
                _ => None,
            }
        }
        r::Expr::FunctionCall {
            function:
                Function::Builtin(
                    function @ (BuiltinFunction::Reverse
                    | BuiltinFunction::Length
                    | BuiltinFunction::ByteLength
                    | BuiltinFunction::CharLength),
                ),
            args,
            ..
        } => {
            let [argument] = args.as_slice() else {
                return None;
            };
            let value = folded_constant_impl(argument, options)?;
            if matches!(*value, r::Value::Null) {
                return Some(value);
            }
            if *function == BuiltinFunction::Reverse {
                return match value.as_ref() {
                    r::Value::String(text) => {
                        Some(Cow::Owned(r::Value::String(text.chars().rev().collect())))
                    }
                    r::Value::Bytes(_) => {
                        let r::Value::Bytes(mut bytes) = value.into_owned() else {
                            unreachable!()
                        };
                        bytes.reverse();
                        Some(Cow::Owned(r::Value::Bytes(bytes)))
                    }
                    _ => None,
                };
            }
            let length = match &*value {
                r::Value::String(text) if *function != BuiltinFunction::ByteLength => {
                    text.chars().count()
                }
                r::Value::String(text) => text.len(),
                r::Value::Bytes(bytes) if *function != BuiltinFunction::CharLength => bytes.len(),
                _ => return None,
            };
            i64::try_from(length)
                .ok()
                .map(r::Value::Int64)
                .map(Cow::Owned)
        }
        r::Expr::FunctionCall {
            function:
                Function::Builtin(
                    function @ (BuiltinFunction::ToHex
                    | BuiltinFunction::FromHex
                    | BuiltinFunction::ToBase32
                    | BuiltinFunction::FromBase32
                    | BuiltinFunction::ToBase64
                    | BuiltinFunction::FromBase64),
                ),
            args,
            error_mode,
            ..
        } => {
            let [argument] = args.as_slice() else {
                return None;
            };
            let value = folded_constant_impl(argument, options)?;
            match (*function, value.as_ref()) {
                (_, r::Value::Null) => Some(value),
                (
                    BuiltinFunction::ToHex | BuiltinFunction::ToBase32 | BuiltinFunction::ToBase64,
                    r::Value::Bytes(bytes),
                ) => {
                    let mut text = String::new();
                    if *function == BuiltinFunction::ToHex {
                        crate::encoding::hex::to_hex(&mut text, bytes);
                    } else {
                        crate::encoding::rfc4648::to_rfc4648(
                            &mut text,
                            bytes,
                            *function == BuiltinFunction::ToBase32,
                        );
                    }
                    Some(Cow::Owned(r::Value::String(text)))
                }
                (
                    BuiltinFunction::FromHex
                    | BuiltinFunction::FromBase32
                    | BuiltinFunction::FromBase64,
                    r::Value::String(text),
                ) => {
                    let mut bytes = Vec::new();
                    let result = if *function == BuiltinFunction::FromHex {
                        crate::encoding::hex::from_hex(&mut bytes, text)
                    } else {
                        crate::encoding::rfc4648::from_rfc4648(
                            &mut bytes,
                            text,
                            *function == BuiltinFunction::FromBase32,
                        )
                    };
                    match result {
                        Ok(()) => Some(Cow::Owned(r::Value::Bytes(bytes))),
                        Err(_) if *error_mode == r::ErrorMode::SafeErrorMode => {
                            Some(Cow::Owned(r::Value::Null))
                        }
                        Err(_) => None,
                    }
                }
                _ => None,
            }
        }
        r::Expr::FunctionCall {
            function: Function::Builtin(function @ (BuiltinFunction::Left | BuiltinFunction::Right)),
            args,
            error_mode,
            ..
        } => {
            let [input, length] = args.as_slice() else {
                return None;
            };
            let input = folded_constant_impl(input, options)?;
            let length = folded_constant_impl(length, options)?;
            let position = match length.as_ref() {
                r::Value::Int64(length) if *function == BuiltinFunction::Right && *length > 0 => {
                    -*length
                }
                r::Value::Int64(_) | r::Value::Null => 1,
                _ => return None,
            };
            folded_substring(
                &[input, Cow::Owned(r::Value::Int64(position)), length],
                *error_mode,
            )
            .map(Cow::Owned)
        }
        r::Expr::FunctionCall {
            function: Function::Builtin(BuiltinFunction::Substr),
            args,
            error_mode,
            ..
        } => {
            let values = folded_arguments(args, options)?;
            folded_substring(&values, *error_mode).map(Cow::Owned)
        }
        r::Expr::FunctionCall {
            function: Function::Builtin(BuiltinFunction::Translate),
            args,
            error_mode,
            ..
        } => {
            let values = folded_arguments(args, options)?;
            folded_translate(&values, *error_mode).map(Cow::Owned)
        }
        r::Expr::FunctionCall {
            function: Function::Builtin(BuiltinFunction::Replace),
            args,
            collation_list,
            ..
        } if collation_list.operation().is_none() => {
            let [input, pattern, replacement] = args.as_slice() else {
                return None;
            };
            let values = [input, pattern, replacement]
                .map(|argument| folded_constant_impl(argument, options));
            let [Some(input), Some(pattern), Some(replacement)] = values else {
                return None;
            };
            match (input.as_ref(), pattern.as_ref(), replacement.as_ref()) {
                (r::Value::Null, _, _) | (_, r::Value::Null, _) | (_, _, r::Value::Null) => {
                    Some(Cow::Owned(r::Value::Null))
                }
                (
                    r::Value::String(input),
                    r::Value::String(pattern),
                    r::Value::String(replacement),
                ) => Some(Cow::Owned(r::Value::String(if pattern.is_empty() {
                    input.clone()
                } else {
                    input.replace(pattern, replacement)
                }))),
                (
                    r::Value::Bytes(input),
                    r::Value::Bytes(pattern),
                    r::Value::Bytes(replacement),
                ) => {
                    let mut remaining = input.as_slice();
                    let mut output = Vec::new();
                    if !pattern.is_empty() {
                        while let Some(index) = remaining
                            .windows(pattern.len())
                            .position(|part| part == pattern)
                        {
                            output.extend_from_slice(&remaining[..index]);
                            output.extend_from_slice(replacement);
                            remaining = &remaining[index + pattern.len()..];
                        }
                    }
                    output.extend_from_slice(remaining);
                    Some(Cow::Owned(r::Value::Bytes(output)))
                }
                _ => None,
            }
        }
        r::Expr::FunctionCall {
            function: Function::Builtin(BuiltinFunction::Concat),
            args,
            ..
        } => {
            let values = folded_arguments(args, options)?;
            if any_null(&values) {
                return Some(Cow::Owned(r::Value::Null));
            }
            concatenation(values).map(Cow::Owned)
        }
        _ => None,
    }
}

fn folded_arguments<'a>(
    args: &'a [r::Expr],
    options: Option<&'a crate::AnalyzeOptions>,
) -> Option<Vec<Cow<'a, r::Value>>> {
    args.iter()
        .map(|argument| folded_constant_impl(argument, options))
        .collect()
}

fn any_null(values: &[Cow<'_, r::Value>]) -> bool {
    values.iter().any(|value| matches!(**value, r::Value::Null))
}

fn value_equality_is_sql_equality(ty: &crate::Type) -> bool {
    matches!(
        ty,
        crate::Type::Bool
            | crate::Type::Int64
            | crate::Type::String
            | crate::Type::Bytes
            | crate::Type::Date
            | crate::Type::Datetime
            | crate::Type::Time
            | crate::Type::Timestamp
    )
}

fn folded_translate(values: &[Cow<'_, r::Value>], error_mode: r::ErrorMode) -> Option<r::Value> {
    use crate::encoding::text::{byte_table, char_table, translate_bytes, translate_str};

    let [input, source, target] = values else {
        return None;
    };
    if any_null(values) {
        return Some(r::Value::Null);
    }
    let result = match (input.as_ref(), source.as_ref(), target.as_ref()) {
        (r::Value::String(input), r::Value::String(source), r::Value::String(target)) => {
            char_table(source, target).and_then(|table| {
                let mut out = String::new();
                translate_str(&mut out, &table, input).map_err(str::to_owned)?;
                Ok(r::Value::String(out))
            })
        }
        (r::Value::Bytes(input), r::Value::Bytes(source), r::Value::Bytes(target)) => {
            byte_table(source, target).and_then(|table| {
                let mut out = Vec::new();
                translate_bytes(&mut out, &table, input).map_err(str::to_owned)?;
                Ok(r::Value::Bytes(out))
            })
        }
        _ => return None,
    };
    match result {
        Ok(value) => Some(value),
        Err(_) if error_mode == r::ErrorMode::SafeErrorMode => Some(r::Value::Null),
        Err(_) => None,
    }
}

fn folded_trim(function: BuiltinFunction, values: &[Cow<'_, r::Value>]) -> Option<r::Value> {
    use crate::encoding::text::{byte_set, trim_bytes, trim_str};

    if !(1..=2).contains(&values.len()) {
        return None;
    }
    if any_null(values) {
        return Some(r::Value::Null);
    }
    let left = function != BuiltinFunction::Rtrim;
    let right = function != BuiltinFunction::Ltrim;
    match values[0].as_ref() {
        r::Value::String(input) => {
            let set = match values.get(1).map(AsRef::as_ref) {
                Some(r::Value::String(set)) => Some(set.as_str()),
                None => None,
                _ => return None,
            };
            Some(r::Value::String(
                trim_str(input, set, left, right).to_owned(),
            ))
        }
        r::Value::Bytes(input) => {
            let r::Value::Bytes(set) = values.get(1)?.as_ref() else {
                return None;
            };
            Some(r::Value::Bytes(
                trim_bytes(input, &byte_set(set), left, right).to_vec(),
            ))
        }
        _ => None,
    }
}

fn folded_substring(values: &[Cow<'_, r::Value>], error_mode: r::ErrorMode) -> Option<r::Value> {
    if !(2..=3).contains(&values.len()) {
        return None;
    }
    if any_null(values) {
        return Some(r::Value::Null);
    }
    let r::Value::Int64(position) = *values[1] else {
        return None;
    };
    let length = if let Some(length) = values.get(2) {
        let r::Value::Int64(length) = **length else {
            return None;
        };
        if length < 0 {
            return (error_mode == r::ErrorMode::SafeErrorMode).then_some(r::Value::Null);
        }
        usize::try_from(length).unwrap_or(usize::MAX)
    } else {
        usize::MAX
    };
    let range = |size: usize| {
        let start = if position < 0 {
            size.saturating_sub(usize::try_from(position.unsigned_abs()).unwrap_or(usize::MAX))
        } else {
            usize::try_from(position.saturating_sub(1).max(0))
                .unwrap_or(usize::MAX)
                .min(size)
        };
        start..start.saturating_add(length).min(size)
    };
    match values[0].as_ref() {
        r::Value::String(text) => {
            let range = range(text.chars().count());
            Some(r::Value::String(
                text.chars().skip(range.start).take(range.len()).collect(),
            ))
        }
        r::Value::Bytes(bytes) => Some(r::Value::Bytes(bytes[range(bytes.len())].to_vec())),
        _ => None,
    }
}

fn folded_array_element<'a>(
    function: BuiltinFunction,
    array: Cow<'a, r::Value>,
    index: &r::Value,
) -> Option<Cow<'a, r::Value>> {
    if matches!(*array, r::Value::Null) || matches!(index, r::Value::Null) {
        return Some(Cow::Owned(r::Value::Null));
    }
    let r::Value::Int64(index) = index else {
        return None;
    };
    let ordinal = matches!(
        function,
        BuiltinFunction::InternalArrayAtOrdinal | BuiltinFunction::InternalSafeArrayAtOrdinal
    );
    let safe = matches!(
        function,
        BuiltinFunction::InternalSafeArrayAtOffset | BuiltinFunction::InternalSafeArrayAtOrdinal
    );
    let index = index
        .checked_sub(i64::from(ordinal))
        .and_then(|index| usize::try_from(index).ok());
    let selected = match array {
        Cow::Borrowed(r::Value::Array(elements)) => index
            .and_then(|index| elements.get(index))
            .map(Cow::Borrowed),
        Cow::Owned(r::Value::Array(elements)) => index
            .and_then(|index| elements.into_iter().nth(index))
            .map(Cow::Owned),
        _ => return None,
    };
    selected.or_else(|| safe.then_some(Cow::Owned(r::Value::Null)))
}

fn concatenation(values: Vec<Cow<'_, r::Value>>) -> Option<r::Value> {
    let mut values = values.into_iter();
    let first = values.next()?;
    if !matches!(&*first, r::Value::String(_) | r::Value::Bytes(_)) {
        return None;
    }
    match first.into_owned() {
        r::Value::String(first) => values
            .try_fold(first, |mut joined, value| {
                let r::Value::String(part) = &*value else {
                    return None;
                };
                joined.push_str(part);
                Some(joined)
            })
            .map(r::Value::String),
        r::Value::Bytes(first) => values
            .try_fold(first, |mut joined, value| {
                let r::Value::Bytes(part) = &*value else {
                    return None;
                };
                joined.extend_from_slice(part);
                Some(joined)
            })
            .map(r::Value::Bytes),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn concat(args: Vec<r::Expr>) -> r::Expr {
        call(BuiltinFunction::Concat, args)
    }

    fn call(function: BuiltinFunction, args: Vec<r::Expr>) -> r::Expr {
        r::Expr::FunctionCall {
            hint_list: Vec::new(),
            function: Function::Builtin(function),
            written_alias: r::WrittenAlias::Canonical,
            args,
            collation_list: Default::default(),
            ty: crate::Type::String,
            error_mode: r::ErrorMode::DefaultErrorMode,
            signature: r::CallSignature::each_argument_required(),
        }
    }

    fn literal(value: r::Value, ty: crate::Type) -> r::Expr {
        r::Expr::Literal {
            value,
            ty,
            has_explicit_type: true,
            float_literal_id: Default::default(),
        }
    }

    #[test]
    fn safe_encoding_folding_keeps_unknown_arguments_unknown() {
        for (function, ty) in [
            (BuiltinFunction::ToHex, crate::Type::Bytes),
            (BuiltinFunction::FromHex, crate::Type::String),
            (BuiltinFunction::ToBase32, crate::Type::Bytes),
            (BuiltinFunction::FromBase32, crate::Type::String),
            (BuiltinFunction::ToBase64, crate::Type::Bytes),
            (BuiltinFunction::FromBase64, crate::Type::String),
        ] {
            let unknown = r::Expr::local_column_ref(r::ResolvedColumn::new(1, "t", "unknown", ty));
            let mut expression = call(function, vec![unknown]);
            let r::Expr::FunctionCall { error_mode, .. } = &mut expression else {
                unreachable!()
            };
            *error_mode = r::ErrorMode::SafeErrorMode;
            assert!(folded_constant(&expression).is_none());
        }
    }

    #[test]
    fn trimming_requires_every_argument_to_be_known_even_beside_null() {
        for function in [
            BuiltinFunction::Trim,
            BuiltinFunction::Ltrim,
            BuiltinFunction::Rtrim,
        ] {
            for ty in [crate::Type::String, crate::Type::Bytes] {
                for unknown_index in 0..2 {
                    let mut args = vec![literal(r::Value::Null, ty.clone()); 2];
                    args[unknown_index] = r::Expr::local_column_ref(r::ResolvedColumn::new(
                        1,
                        "t",
                        "unknown",
                        ty.clone(),
                    ));
                    assert!(folded_constant(&call(function, args)).is_none());
                }
            }
        }
    }

    #[test]
    fn left_and_right_require_known_arguments_before_null_or_safe_error_folding() {
        for function in [BuiltinFunction::Left, BuiltinFunction::Right] {
            for error_mode in [r::ErrorMode::DefaultErrorMode, r::ErrorMode::SafeErrorMode] {
                for unknown_index in 0..2 {
                    for known_value in [r::Value::Null, r::Value::Int64(-1)] {
                        if unknown_index == 1 && !matches!(known_value, r::Value::Null) {
                            continue;
                        }
                        let mut args = vec![
                            literal(r::Value::Null, crate::Type::String),
                            literal(r::Value::Null, crate::Type::Int64),
                        ];
                        args[1 - unknown_index] =
                            literal(known_value, args[1 - unknown_index].ty().clone());
                        args[unknown_index] = r::Expr::local_column_ref(r::ResolvedColumn::new(
                            1,
                            "t",
                            "unknown",
                            args[unknown_index].ty().clone(),
                        ));
                        let mut expression = call(function, args);
                        let r::Expr::FunctionCall {
                            error_mode: mode, ..
                        } = &mut expression
                        else {
                            unreachable!()
                        };
                        *mode = error_mode;
                        assert!(folded_constant(&expression).is_none());
                    }
                }
            }
        }
    }

    #[test]
    fn substring_requires_known_arguments_before_null_or_safe_error_folding() {
        for error_mode in [r::ErrorMode::DefaultErrorMode, r::ErrorMode::SafeErrorMode] {
            for unknown_index in 0..3 {
                for null_index in 0..3 {
                    if unknown_index == null_index {
                        continue;
                    }
                    let mut args = vec![
                        literal(r::Value::String("known".to_owned()), crate::Type::String),
                        literal(r::Value::Int64(1), crate::Type::Int64),
                        literal(r::Value::Int64(-1), crate::Type::Int64),
                    ];
                    args[unknown_index] = r::Expr::local_column_ref(r::ResolvedColumn::new(
                        1,
                        "t",
                        "unknown",
                        args[unknown_index].ty().clone(),
                    ));
                    let mut expression = call(BuiltinFunction::Substr, args);
                    let r::Expr::FunctionCall {
                        error_mode: mode, ..
                    } = &mut expression
                    else {
                        unreachable!()
                    };
                    *mode = error_mode;
                    assert!(folded_constant(&expression).is_none());
                    let r::Expr::FunctionCall { args, .. } = &mut expression else {
                        unreachable!()
                    };
                    args[null_index] = literal(r::Value::Null, args[null_index].ty().clone());
                    assert!(folded_constant(&expression).is_none());
                }
            }
        }
    }

    #[test]
    fn string_transforms_preserve_unknown_arguments_even_beside_null() {
        for function in [
            BuiltinFunction::Lower,
            BuiltinFunction::Upper,
            BuiltinFunction::Reverse,
            BuiltinFunction::Length,
            BuiltinFunction::ByteLength,
            BuiltinFunction::CharLength,
        ] {
            let unknown =
                r::Expr::local_column_ref(r::ResolvedColumn::new(1, "t", "s", crate::Type::String));
            let mut transformed = call(function, vec![unknown]);
            if !matches!(
                function,
                BuiltinFunction::Lower | BuiltinFunction::Upper | BuiltinFunction::Reverse
            ) {
                let r::Expr::FunctionCall { ty, .. } = &mut transformed else {
                    unreachable!()
                };
                *ty = crate::Type::Int64;
            }
            assert!(folded_constant(&transformed).is_none());
            assert!(
                folded_constant(&concat(vec![
                    literal(r::Value::Null, crate::Type::String),
                    r::Expr::cast(transformed, crate::Type::String),
                ]))
                .is_none()
            );
        }
    }

    #[test]
    fn replacement_requires_known_operands_even_beside_null() {
        for unknown_index in 0..3 {
            for null_index in 0..3 {
                if unknown_index == null_index {
                    continue;
                }
                let mut args =
                    vec![literal(r::Value::String("a".to_owned()), crate::Type::String); 3];
                args[unknown_index] = r::Expr::local_column_ref(r::ResolvedColumn::new(
                    1,
                    "t",
                    "s",
                    crate::Type::String,
                ));
                args[null_index] = literal(r::Value::Null, crate::Type::String);
                assert!(folded_constant(&call(BuiltinFunction::Replace, args)).is_none());
            }
        }
    }

    #[test]
    fn replacement_does_not_fold_collated_values_as_raw_strings() {
        let mut expression = call(
            BuiltinFunction::Replace,
            ["a", "A", ""]
                .into_iter()
                .map(|value| literal(r::Value::String(value.to_owned()), crate::Type::String))
                .collect(),
        );
        let r::Expr::FunctionCall { collation_list, .. } = &mut expression else {
            unreachable!();
        };
        *collation_list = r::OperationCollation::one(crate::types::Collation::UndCi);
        assert!(folded_constant(&expression).is_none());
    }

    #[test]
    fn nullif_requires_both_operands_to_be_known_even_when_first_is_null() {
        let unknown =
            r::Expr::local_column_ref(r::ResolvedColumn::new(1, "t", "s", crate::Type::String));
        for first in [r::Value::Null, r::Value::String("known".to_owned())] {
            assert!(
                folded_constant(&call(
                    BuiltinFunction::Nullif,
                    vec![literal(first, crate::Type::String), unknown.clone()],
                ))
                .is_none()
            );
        }
    }

    #[test]
    fn nullif_leaves_unmeasured_comparison_types_unknown() {
        let value = literal(r::Value::Float64(1.0), crate::Type::Float64);
        assert!(
            folded_constant(&call(BuiltinFunction::Nullif, vec![value.clone(), value])).is_none()
        );
    }

    #[test]
    fn nullif_does_not_compare_collated_strings_as_raw_values() {
        let mut expression = call(
            BuiltinFunction::Nullif,
            vec![
                literal(r::Value::String("a".to_owned()), crate::Type::String),
                literal(r::Value::String("A".to_owned()), crate::Type::String),
            ],
        );
        let r::Expr::FunctionCall { collation_list, .. } = &mut expression else {
            unreachable!();
        };
        *collation_list = r::OperationCollation::one(crate::types::Collation::UndCi);
        assert!(folded_constant(&expression).is_none());
    }

    #[test]
    fn projected_struct_fields_require_every_constructor_input_to_be_known() {
        let known = literal(r::Value::String("known".to_owned()), crate::Type::String);
        let unknown =
            r::Expr::local_column_ref(r::ResolvedColumn::new(1, "t", "s", crate::Type::String));
        let ty = crate::Type::Struct(std::sync::Arc::new(vec![
            crate::types::StructField::named("a", crate::Type::String),
            crate::types::StructField::named("b", crate::Type::String),
        ]));
        for fields in [
            vec![known.clone(), unknown.clone()],
            vec![unknown, known.clone()],
        ] {
            let constructor = r::Expr::MakeStruct {
                fields,
                ty: ty.clone(),
            };
            assert!(folded_constant(&constructor).is_none());
            for field_idx in 0..2 {
                let projection = r::Expr::GetStructField {
                    expr: Box::new(constructor.clone()),
                    field_idx,
                    ty: crate::Type::String,
                    field_expr_is_positional: false,
                };
                assert!(folded_constant(&projection).is_none());
            }
        }
        assert_eq!(
            folded_constant(&r::Expr::MakeStruct {
                fields: vec![known, literal(r::Value::Null, crate::Type::String)],
                ty,
            })
            .as_deref(),
            Some(&r::Value::Struct(vec![
                r::Value::String("known".to_owned()),
                r::Value::Null,
            ])),
        );
    }

    #[test]
    fn selectors_require_known_decisions_and_selected_values() {
        let unknown_string =
            r::Expr::local_column_ref(r::ResolvedColumn::new(1, "t", "s", crate::Type::String));
        let unknown_bool =
            r::Expr::local_column_ref(r::ResolvedColumn::new(2, "t", "b", crate::Type::Bool));
        let null = literal(r::Value::Null, crate::Type::String);
        let known = literal(r::Value::String("known".to_owned()), crate::Type::String);
        let yes = literal(r::Value::Bool(true), crate::Type::Bool);
        for function in [BuiltinFunction::Coalesce, BuiltinFunction::Ifnull] {
            for args in [
                vec![unknown_string.clone(), known.clone()],
                vec![null.clone(), unknown_string.clone()],
            ] {
                assert!(folded_constant(&call(function, args)).is_none());
            }
            assert_eq!(
                folded_constant(&call(function, vec![known.clone(), unknown_string.clone()]))
                    .as_deref(),
                Some(&r::Value::String("known".to_owned())),
            );
        }
        for args in [
            vec![unknown_bool.clone(), known.clone(), known.clone()],
            vec![yes.clone(), unknown_string.clone(), known.clone()],
        ] {
            assert!(folded_constant(&call(BuiltinFunction::If, args)).is_none());
        }
        for args in [
            vec![unknown_bool.clone(), known.clone(), known.clone()],
            vec![yes.clone(), unknown_string, known.clone()],
            vec![
                unknown_bool.clone(),
                known.clone(),
                yes.clone(),
                known.clone(),
                null.clone(),
            ],
        ] {
            assert!(folded_constant(&call(BuiltinFunction::InternalCaseNoValue, args)).is_none());
        }
        assert_eq!(
            folded_constant(&call(
                BuiltinFunction::InternalCaseNoValue,
                vec![yes, known.clone(), unknown_bool, known, null],
            ))
            .as_deref(),
            Some(&r::Value::String("known".to_owned())),
        );
    }

    #[test]
    fn simple_case_requires_known_decisions_and_selected_values() {
        let unknown =
            r::Expr::local_column_ref(r::ResolvedColumn::new(1, "t", "s", crate::Type::String));
        let known = literal(r::Value::String("known".to_owned()), crate::Type::String);
        let null = literal(r::Value::Null, crate::Type::String);
        for args in [
            vec![unknown.clone(), known.clone(), known.clone(), null.clone()],
            vec![known.clone(), unknown.clone(), known.clone(), null.clone()],
            vec![known.clone(), known.clone(), unknown.clone(), null.clone()],
            vec![known.clone(), null.clone(), null.clone(), unknown.clone()],
        ] {
            assert!(folded_constant(&call(BuiltinFunction::InternalCaseWithValue, args)).is_none());
        }
        assert_eq!(
            folded_constant(&call(
                BuiltinFunction::InternalCaseWithValue,
                vec![
                    known.clone(),
                    known.clone(),
                    known,
                    unknown.clone(),
                    null,
                    unknown,
                ],
            ))
            .as_deref(),
            Some(&r::Value::String("known".to_owned())),
        );
    }

    #[test]
    fn simple_case_does_not_use_structural_equality_for_decimal_or_collated_operands() {
        let yes = literal(r::Value::String("yes".to_owned()), crate::Type::String);
        let no = literal(r::Value::String("no".to_owned()), crate::Type::String);
        let decimal = call(
            BuiltinFunction::InternalCaseWithValue,
            vec![
                literal(r::Value::Decimal("1.0".to_owned()), crate::Type::Numeric),
                literal(r::Value::Decimal("1.00".to_owned()), crate::Type::Numeric),
                yes.clone(),
                no.clone(),
            ],
        );
        assert!(folded_constant(&decimal).is_none());
        let mut collated = call(
            BuiltinFunction::InternalCaseWithValue,
            vec![
                literal(r::Value::String("A".to_owned()), crate::Type::String),
                literal(r::Value::String("a".to_owned()), crate::Type::String),
                yes,
                no,
            ],
        );
        let r::Expr::FunctionCall { collation_list, .. } = &mut collated else {
            unreachable!()
        };
        *collation_list = r::OperationCollation::one(crate::types::Collation::UndCi);
        assert!(folded_constant(&collated).is_none());
    }

    #[test]
    fn array_selection_preserves_unknown_inputs_and_unsafe_bounds() {
        let known = literal(r::Value::String("known".to_owned()), crate::Type::String);
        let unknown =
            r::Expr::local_column_ref(r::ResolvedColumn::new(1, "t", "s", crate::Type::String));
        let mut constructor = call(BuiltinFunction::InternalMakeArray, vec![known, unknown]);
        let r::Expr::FunctionCall { ty, .. } = &mut constructor else {
            unreachable!()
        };
        *ty = crate::Type::Array(std::sync::Arc::new(crate::Type::String));
        assert!(
            folded_constant(&call(
                BuiltinFunction::InternalArrayAtOffset,
                vec![constructor, literal(r::Value::Int64(0), crate::Type::Int64)],
            ))
            .is_none()
        );
        for (function, index) in [
            (BuiltinFunction::InternalArrayAtOffset, -1),
            (BuiltinFunction::InternalArrayAtOffset, 1),
            (BuiltinFunction::InternalArrayAtOrdinal, 0),
            (BuiltinFunction::InternalArrayAtOrdinal, i64::MIN),
        ] {
            let array = literal(
                r::Value::Array(vec![r::Value::String("known".to_owned())]),
                crate::Type::Array(std::sync::Arc::new(crate::Type::String)),
            );
            assert!(
                folded_constant(&call(
                    function,
                    vec![array, literal(r::Value::Int64(index), crate::Type::Int64)],
                ))
                .is_none()
            );
        }
    }

    #[test]
    fn concat_null_requires_every_argument_to_be_foldable() {
        let null = r::Expr::Literal {
            value: r::Value::Null,
            ty: crate::Type::String,
            has_explicit_type: true,
            float_literal_id: Default::default(),
        };
        let unknown =
            r::Expr::local_column_ref(r::ResolvedColumn::new(1, "t", "s", crate::Type::String));
        for args in [
            vec![null.clone(), unknown.clone()],
            vec![unknown.clone(), null.clone()],
            vec![null.clone(), concat(vec![null.clone(), unknown])],
        ] {
            assert!(folded_constant(&concat(args)).is_none());
        }
        assert_eq!(
            folded_constant(&concat(vec![null.clone(), concat(vec![null])])).as_deref(),
            Some(&r::Value::Null),
        );
    }

    #[test]
    fn concatenation_reuses_owned_string_and_bytes_buffers() {
        let mut buffer = String::with_capacity(16);
        buffer.push_str("first");
        let string_address = buffer.as_ptr();
        let joined = concatenation(vec![
            Cow::Owned(r::Value::String(buffer)),
            Cow::Borrowed(&r::Value::String("last".into())),
        ]);
        let Some(r::Value::String(joined)) = joined else {
            panic!("string concatenation returns a string");
        };
        assert_eq!(joined, "firstlast");
        assert_eq!(joined.as_ptr(), string_address);

        let mut buffer = Vec::with_capacity(16);
        buffer.extend_from_slice(b"first");
        let bytes_address = buffer.as_ptr();
        let joined = concatenation(vec![
            Cow::Owned(r::Value::Bytes(buffer)),
            Cow::Borrowed(&r::Value::Bytes(b"last".to_vec())),
        ]);
        let Some(r::Value::Bytes(joined)) = joined else {
            panic!("bytes concatenation returns bytes");
        };
        assert_eq!(joined, b"firstlast");
        assert_eq!(joined.as_ptr(), bytes_address);
    }
}
