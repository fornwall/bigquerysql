use crate::encoding::rfc4648::Base;
use crate::encoding::{hex, text};
use crate::function::{BuiltinFunction, Function};
use crate::resolved as r;
use crate::resolved::Value as V;
use crate::{AnalyzeOptions, Type};
use std::borrow::Cow;

/// The value of a constant expression, for the functions whose results are known to match
/// BigQuery's.
pub(crate) fn folded_constant(expr: &r::Expr) -> Option<Cow<'_, r::Value>> {
    fold(expr, None)
}

/// [`folded_constant`], with query parameters replaced by their values.
pub(crate) fn folded_constant_with_parameters<'a>(
    expr: &'a r::Expr,
    options: &'a AnalyzeOptions,
) -> Option<Cow<'a, r::Value>> {
    fold(expr, Some(options))
}

fn fold<'a>(expr: &'a r::Expr, options: Option<&'a AnalyzeOptions>) -> Option<Cow<'a, r::Value>> {
    match expr {
        r::Expr::Literal { value, .. } => Some(Cow::Borrowed(value)),
        r::Expr::Constant { constant, .. } => constant.value.as_ref().map(Cow::Borrowed),
        r::Expr::Parameter { binding, .. } => {
            options?.query_parameter_value(binding).map(Cow::Borrowed)
        }
        r::Expr::MakeStruct { fields, .. } => {
            Some(Cow::Owned(V::Struct(fold_all(fields, options)?)))
        }
        r::Expr::GetStructField {
            expr, field_idx, ..
        } => match fold(expr, options)? {
            Cow::Borrowed(V::Struct(fields)) => fields.get(*field_idx).map(Cow::Borrowed),
            Cow::Owned(V::Struct(fields)) => fields.into_iter().nth(*field_idx).map(Cow::Owned),
            value => Some(value).filter(|value| is_null(value)),
        },
        r::Expr::Cast {
            expr, format: None, ..
        } => fold(expr, options).filter(|value| is_null(value)),
        r::Expr::FunctionCall {
            function: Function::Builtin(function),
            args,
            collation_list,
            error_mode,
            ..
        } => {
            let collated = collation_list.operation().is_some();
            fold_call(*function, args, collated, *error_mode, options)
        }
        _ => None,
    }
}

fn fold_all(args: &[r::Expr], options: Option<&AnalyzeOptions>) -> Option<Vec<r::Value>> {
    args.iter()
        .map(|argument| fold(argument, options).map(Cow::into_owned))
        .collect()
}

fn is_null(value: &r::Value) -> bool {
    matches!(value, V::Null)
}

/// Whether two values of the type are equal in SQL exactly when they are equal here.
fn compares_as_value(ty: &Type) -> bool {
    matches!(
        ty,
        Type::Bool
            | Type::Int64
            | Type::String
            | Type::Bytes
            | Type::Date
            | Type::Datetime
            | Type::Time
            | Type::Timestamp
    )
}

fn fold_call<'a>(
    function: BuiltinFunction,
    args: &'a [r::Expr],
    collated: bool,
    error_mode: r::ErrorMode,
    options: Option<&'a AnalyzeOptions>,
) -> Option<Cow<'a, r::Value>> {
    use BuiltinFunction as B;

    match function {
        B::InternalMakeArray => Some(Cow::Owned(V::Array(fold_all(args, options)?))),
        B::Nullif if !collated => {
            let [first, second] = args else {
                return None;
            };
            if !compares_as_value(first.ty()) {
                return None;
            }
            let (first, second) = (fold(first, options)?, fold(second, options)?);
            Some(if first == second {
                Cow::Owned(V::Null)
            } else {
                first
            })
        }
        B::Coalesce | B::Ifnull => {
            for argument in args {
                let value = fold(argument, options)?;
                if !is_null(&value) {
                    return Some(value);
                }
            }
            Some(Cow::Owned(V::Null))
        }
        B::If | B::InternalCaseNoValue => fold_case(args, options, |condition| match condition {
            V::Bool(holds) => Some(*holds),
            V::Null => Some(false),
            _ => None,
        }),
        B::InternalCaseWithValue if !collated => {
            let (base, args) = args.split_first()?;
            if !compares_as_value(base.ty()) {
                return None;
            }
            let base = fold(base, options)?;
            fold_case(args, options, |when| Some(!is_null(when) && *base == *when))
        }
        B::InternalArrayAtOffset
        | B::InternalArrayAtOrdinal
        | B::InternalSafeArrayAtOffset
        | B::InternalSafeArrayAtOrdinal
        | B::Trim
        | B::Ltrim
        | B::Rtrim
        | B::Lower
        | B::Upper
        | B::Reverse
        | B::Length
        | B::ByteLength
        | B::CharLength
        | B::ToHex
        | B::FromHex
        | B::ToBase32
        | B::FromBase32
        | B::ToBase64
        | B::FromBase64
        | B::Left
        | B::Right
        | B::Substr
        | B::Translate
        | B::Concat => fold_strict_call(function, args, error_mode, options),
        B::Replace if !collated => fold_strict_call(function, args, error_mode, options),
        _ => None,
    }
}

/// Folds `condition, value, ..., otherwise` to the value of the first condition that holds.
fn fold_case<'a>(
    args: &'a [r::Expr],
    options: Option<&'a AnalyzeOptions>,
    holds: impl Fn(&r::Value) -> Option<bool>,
) -> Option<Cow<'a, r::Value>> {
    let (otherwise, branches) = args.split_last()?;
    let (branches, []) = branches.as_chunks::<2>() else {
        return None;
    };
    for [condition, value] in branches {
        let condition = fold(condition, options)?;
        if holds(&condition)? {
            return fold(value, options);
        }
    }
    fold(otherwise, options)
}

/// Folds a function that evaluates every argument and is NULL when one of them is.
fn fold_strict_call<'a>(
    function: BuiltinFunction,
    args: &'a [r::Expr],
    error_mode: r::ErrorMode,
    options: Option<&'a AnalyzeOptions>,
) -> Option<Cow<'a, r::Value>> {
    use BuiltinFunction as B;

    let mut values = args
        .iter()
        .map(|argument| fold(argument, options))
        .collect::<Option<Vec<_>>>()?;
    if values.iter().any(|value| is_null(value)) {
        return Some(Cow::Owned(V::Null));
    }
    if function == B::Concat {
        return concat(values).map(Cow::Owned);
    }
    if let [array, index] = &values[..]
        && let (V::Array(_), V::Int64(index)) = (&**array, &**index)
    {
        let index = *index;
        return array_element(function, values.swap_remove(0), index);
    }
    let values: Vec<&r::Value> = values.iter().map(AsRef::as_ref).collect();
    let result = match (function, &values[..]) {
        (B::Lower | B::Upper, [V::String(input)]) => {
            Some(V::String(text::case_map_str(input, function == B::Upper)))
        }
        (B::Lower | B::Upper, [V::Bytes(input)]) => {
            Some(V::Bytes(text::case_map_bytes(input, function == B::Upper)))
        }
        (B::Reverse, [V::String(input)]) => Some(V::String(input.chars().rev().collect())),
        (B::Reverse, [V::Bytes(input)]) => Some(V::Bytes(input.iter().rev().copied().collect())),
        (B::Length | B::CharLength, [V::String(input)]) => {
            Some(V::Int64(input.chars().count() as i64))
        }
        (B::ByteLength, [V::String(input)]) => Some(V::Int64(input.len() as i64)),
        (B::Length | B::ByteLength, [V::Bytes(input)]) => Some(V::Int64(input.len() as i64)),
        (B::ToHex, [V::Bytes(input)]) => {
            let mut out = String::new();
            hex::to_hex(&mut out, input);
            Some(V::String(out))
        }
        (B::ToBase32 | B::ToBase64, [V::Bytes(input)]) => {
            let mut out = String::new();
            let base = if function == B::ToBase32 {
                Base::Base32
            } else {
                Base::Base64
            };
            base.encode(&mut out, input);
            Some(V::String(out))
        }
        (B::FromHex, [V::String(input)]) => {
            let mut out = Vec::new();
            hex::from_hex(&mut out, input).ok()?;
            Some(V::Bytes(out))
        }
        (B::FromBase32 | B::FromBase64, [V::String(input)]) => {
            let mut out = Vec::new();
            let base = if function == B::FromBase32 {
                Base::Base32
            } else {
                Base::Base64
            };
            base.decode(&mut out, input).ok()?;
            Some(V::Bytes(out))
        }
        (B::Trim | B::Ltrim | B::Rtrim, [V::String(input), rest @ ..]) => {
            let set = match rest {
                [] => None,
                [V::String(set)] => Some(set.as_str()),
                _ => return None,
            };
            let trimmed = text::trim_str(input, set, function != B::Rtrim, function != B::Ltrim);
            Some(V::String(trimmed.to_owned()))
        }
        (B::Trim | B::Ltrim | B::Rtrim, [V::Bytes(input), V::Bytes(set)]) => {
            let set = text::byte_set(set);
            let trimmed = text::trim_bytes(input, &set, function != B::Rtrim, function != B::Ltrim);
            Some(V::Bytes(trimmed.to_vec()))
        }
        (B::Left, [input, V::Int64(length)]) => substring(input, 1, Some(*length)),
        (B::Right, [input, V::Int64(length)]) => {
            substring(input, if *length > 0 { -*length } else { 1 }, Some(*length))
        }
        (B::Substr, [input, V::Int64(position)]) => substring(input, *position, None),
        (B::Substr, [input, V::Int64(position), V::Int64(length)]) => {
            substring(input, *position, Some(*length))
        }
        (B::Translate, [V::String(input), V::String(from), V::String(to)]) => {
            text::char_table(from, to).ok().and_then(|table| {
                let mut out = String::new();
                text::translate_str(&mut out, &table, input).ok()?;
                Some(V::String(out))
            })
        }
        (B::Translate, [V::Bytes(input), V::Bytes(from), V::Bytes(to)]) => {
            text::byte_table(from, to).ok().and_then(|table| {
                let mut out = Vec::new();
                text::translate_bytes(&mut out, &table, input).ok()?;
                Some(V::Bytes(out))
            })
        }
        (B::Replace, [V::String(input), V::String(from), V::String(to)]) => {
            Some(V::String(if from.is_empty() {
                input.clone()
            } else {
                input.replace(from, to)
            }))
        }
        (B::Replace, [V::Bytes(input), V::Bytes(from), V::Bytes(to)]) => {
            Some(V::Bytes(replace_bytes(input, from, to)))
        }
        _ => return None,
    };
    match result {
        None if error_mode == r::ErrorMode::SafeErrorMode => Some(Cow::Owned(V::Null)),
        result => result.map(Cow::Owned),
    }
}

fn replace_bytes(input: &[u8], from: &[u8], to: &[u8]) -> Vec<u8> {
    let mut rest = input;
    let mut out = Vec::new();
    if !from.is_empty() {
        while let Some(at) = rest.windows(from.len()).position(|part| part == from) {
            out.extend_from_slice(&rest[..at]);
            out.extend_from_slice(to);
            rest = &rest[at + from.len()..];
        }
    }
    out.extend_from_slice(rest);
    out
}

/// `SUBSTR(input, position, length)`; `None` when the call is an error.
fn substring(input: &r::Value, position: i64, length: Option<i64>) -> Option<r::Value> {
    let saturate = |value: u64| usize::try_from(value).unwrap_or(usize::MAX);
    let length = match length {
        None => usize::MAX,
        Some(length) => saturate(u64::try_from(length).ok()?),
    };
    let start = |size: usize| match u64::try_from(position) {
        Ok(position) => saturate(position.saturating_sub(1)).min(size),
        Err(_) => size.saturating_sub(saturate(position.unsigned_abs())),
    };
    match input {
        V::String(text) => {
            let start = start(text.chars().count());
            Some(V::String(text.chars().skip(start).take(length).collect()))
        }
        V::Bytes(bytes) => {
            let rest = &bytes[start(bytes.len())..];
            Some(V::Bytes(rest[..length.min(rest.len())].to_vec()))
        }
        _ => None,
    }
}

fn array_element(
    function: BuiltinFunction,
    array: Cow<'_, r::Value>,
    index: i64,
) -> Option<Cow<'_, r::Value>> {
    use BuiltinFunction as B;

    let first = match function {
        B::InternalArrayAtOffset | B::InternalSafeArrayAtOffset => 0,
        B::InternalArrayAtOrdinal | B::InternalSafeArrayAtOrdinal => 1,
        _ => return None,
    };
    let index = index
        .checked_sub(first)
        .and_then(|index| usize::try_from(index).ok());
    let element = index.and_then(|index| match array {
        Cow::Borrowed(V::Array(elements)) => elements.get(index).map(Cow::Borrowed),
        Cow::Owned(V::Array(elements)) => elements.into_iter().nth(index).map(Cow::Owned),
        _ => None,
    });
    let safe = matches!(
        function,
        B::InternalSafeArrayAtOffset | B::InternalSafeArrayAtOrdinal
    );
    element.or_else(|| safe.then_some(Cow::Owned(V::Null)))
}

fn concat(values: Vec<Cow<'_, r::Value>>) -> Option<r::Value> {
    let mut values = values.into_iter();
    let mut joined = values.next()?.into_owned();
    for value in values {
        match (&mut joined, &*value) {
            (V::String(joined), V::String(part)) => joined.push_str(part),
            (V::Bytes(joined), V::Bytes(part)) => joined.extend_from_slice(part),
            _ => return None,
        }
    }
    matches!(joined, V::String(_) | V::Bytes(_)).then_some(joined)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::{Collation, StructField};
    use BuiltinFunction as B;
    use std::sync::Arc;

    fn call_with(
        function: B,
        args: &[r::Expr],
        collation_list: r::OperationCollation,
        error_mode: r::ErrorMode,
    ) -> r::Expr {
        r::Expr::FunctionCall {
            hint_list: Vec::new(),
            function: Function::Builtin(function),
            alias: None,
            args: args.to_vec(),
            collation_list,
            ty: Type::String,
            error_mode,
            signature: r::CallSignature::each_argument_required(),
        }
    }

    fn call(function: B, args: &[r::Expr]) -> r::Expr {
        call_with(
            function,
            args,
            Default::default(),
            r::ErrorMode::DefaultErrorMode,
        )
    }

    fn collated_call(function: B, args: &[r::Expr]) -> r::Expr {
        let und_ci = r::OperationCollation::new(Collation::UndCi, Collation::default());
        call_with(function, args, und_ci, r::ErrorMode::DefaultErrorMode)
    }

    fn literal(value: r::Value, ty: Type) -> r::Expr {
        r::Expr::typed_literal(value, ty)
    }

    fn text(value: &str) -> r::Expr {
        literal(V::String(value.to_owned()), Type::String)
    }

    fn int(value: i64) -> r::Expr {
        literal(V::Int64(value), Type::Int64)
    }

    fn null() -> r::Expr {
        literal(V::Null, Type::String)
    }

    fn unknown(ty: Type) -> r::Expr {
        r::Expr::local_column_ref(r::ResolvedColumn::new(1, "t", "unknown", ty))
    }

    #[track_caller]
    fn assert_unknown(expr: &r::Expr) {
        assert_eq!(folded_constant(expr), None);
    }

    #[track_caller]
    fn assert_known(expr: &r::Expr) {
        assert_eq!(
            folded_constant(expr).as_deref(),
            Some(&V::String("known".to_owned()))
        );
    }

    #[test]
    fn an_unknown_argument_makes_a_call_unknown_even_beside_null_or_under_safe() {
        let bytes = || literal(V::Bytes(b"6b".to_vec()), Type::Bytes);
        let mut calls = vec![
            (B::Substr, vec![text("known"), int(1), int(-1)]),
            (B::Replace, vec![text("a"), text("a"), text("a")]),
            (B::Nullif, vec![text("known"), text("known")]),
            (B::Concat, vec![text("known"), text("known")]),
            (B::Left, vec![text("known"), int(-1)]),
            (B::Right, vec![text("known"), int(-1)]),
        ];
        for function in [B::ToHex, B::ToBase32, B::ToBase64] {
            calls.push((function, vec![bytes()]));
        }
        for function in [
            B::FromHex,
            B::FromBase32,
            B::FromBase64,
            B::Lower,
            B::Upper,
            B::Reverse,
            B::Length,
            B::ByteLength,
            B::CharLength,
        ] {
            calls.push((function, vec![text("6b")]));
        }
        for function in [B::Trim, B::Ltrim, B::Rtrim] {
            calls.push((function, vec![text("known"), text("k")]));
            calls.push((function, vec![bytes(), bytes()]));
        }
        for (function, args) in calls {
            for unknown_index in 0..args.len() {
                for nulls in 0..1 << args.len() {
                    let args: Vec<_> = args
                        .iter()
                        .enumerate()
                        .map(|(index, arg)| match arg.ty().clone() {
                            ty if index == unknown_index => unknown(ty),
                            ty if nulls & (1 << index) != 0 => literal(V::Null, ty),
                            _ => arg.clone(),
                        })
                        .collect();
                    for mode in [r::ErrorMode::DefaultErrorMode, r::ErrorMode::SafeErrorMode] {
                        let call = call_with(function, &args, Default::default(), mode);
                        assert_unknown(&call);
                        let text = r::Expr::cast(call, Type::String);
                        assert_unknown(&self::call(B::Concat, &[null(), text]));
                    }
                }
            }
        }
    }

    #[test]
    fn values_whose_sql_equality_differs_from_ours_are_not_compared() {
        let (yes, no) = (text("yes"), text("no"));
        let decimal = |digits: &str| literal(V::Decimal(digits.to_owned()), Type::Numeric);
        let float = literal(V::Float64(1.0), Type::Float64);
        assert_unknown(&call(B::Nullif, &[float.clone(), float]));
        assert_unknown(&call(
            B::InternalCaseWithValue,
            &[decimal("1.0"), decimal("1.00"), yes.clone(), no.clone()],
        ));
        assert_unknown(&collated_call(B::Nullif, &[text("a"), text("A")]));
        assert_unknown(&collated_call(
            B::Replace,
            &[text("a"), text("A"), text("")],
        ));
        assert_unknown(&collated_call(
            B::InternalCaseWithValue,
            &[text("A"), text("a"), yes, no],
        ));
    }

    #[test]
    fn a_struct_field_is_known_when_every_field_is() {
        let ty = Type::Struct(Arc::new(vec![
            StructField::named("a", Type::String),
            StructField::named("b", Type::String),
        ]));
        let make = |fields: [r::Expr; 2]| r::Expr::MakeStruct {
            fields: fields.to_vec(),
            ty: ty.clone(),
        };
        for fields in [
            [text("known"), unknown(Type::String)],
            [unknown(Type::String), text("known")],
        ] {
            let constructor = make(fields);
            assert_unknown(&constructor);
            for field_idx in 0..2 {
                assert_unknown(&r::Expr::GetStructField {
                    expr: Box::new(constructor.clone()),
                    field_idx,
                    ty: Type::String,
                    field_expr_is_positional: false,
                });
            }
        }
        assert_eq!(
            folded_constant(&make([text("known"), null()])).as_deref(),
            Some(&V::Struct(vec![V::String("known".to_owned()), V::Null])),
        );
    }

    #[test]
    fn a_selection_needs_its_decisions_and_the_value_it_selects() {
        let known = || text("known");
        let column = || unknown(Type::String);
        let condition = || unknown(Type::Bool);
        let yes = || literal(V::Bool(true), Type::Bool);
        for function in [B::Coalesce, B::Ifnull] {
            assert_unknown(&call(function, &[column(), known()]));
            assert_unknown(&call(function, &[null(), column()]));
            assert_known(&call(function, &[known(), column()]));
        }
        for function in [B::If, B::InternalCaseNoValue] {
            assert_unknown(&call(function, &[condition(), known(), known()]));
            assert_unknown(&call(function, &[yes(), column(), known()]));
        }
        assert_unknown(&call(
            B::InternalCaseNoValue,
            &[condition(), known(), yes(), known(), null()],
        ));
        assert_known(&call(
            B::InternalCaseNoValue,
            &[yes(), known(), condition(), known(), null()],
        ));
        for args in [
            [column(), known(), known(), null()],
            [known(), column(), known(), null()],
            [known(), known(), column(), null()],
            [known(), null(), null(), column()],
        ] {
            assert_unknown(&call(B::InternalCaseWithValue, &args));
        }
        assert_known(&call(
            B::InternalCaseWithValue,
            &[known(), known(), known(), column(), null(), column()],
        ));
    }

    #[test]
    fn an_array_element_needs_a_known_array_and_a_valid_index() {
        let array = call(
            B::InternalMakeArray,
            &[text("known"), unknown(Type::String)],
        );
        assert_unknown(&call(B::InternalArrayAtOffset, &[array, int(0)]));
        let array = literal(
            V::Array(vec![V::String("known".to_owned())]),
            Type::Array(Arc::new(Type::String)),
        );
        for (function, index) in [
            (B::InternalArrayAtOffset, -1),
            (B::InternalArrayAtOffset, 1),
            (B::InternalArrayAtOrdinal, 0),
            (B::InternalArrayAtOrdinal, i64::MIN),
        ] {
            assert_unknown(&call(function, &[array.clone(), int(index)]));
        }
    }

    #[test]
    fn concat_of_known_nulls_is_null() {
        let inner = call(B::Concat, &[null()]);
        assert_eq!(
            folded_constant(&call(B::Concat, &[null(), inner])).as_deref(),
            Some(&V::Null),
        );
        let inner = call(B::Concat, &[null(), unknown(Type::String)]);
        assert_unknown(&call(B::Concat, &[null(), inner]));
    }

    #[test]
    fn concat_appends_to_the_first_value() {
        let mut buffer = String::with_capacity(16);
        buffer.push_str("first");
        let address = buffer.as_ptr();
        let last = V::String("last".to_owned());
        let Some(V::String(joined)) =
            concat(vec![Cow::Owned(V::String(buffer)), Cow::Borrowed(&last)])
        else {
            panic!("concatenated strings are a string");
        };
        assert_eq!((joined.as_str(), joined.as_ptr()), ("firstlast", address));

        let mut buffer = Vec::with_capacity(16);
        buffer.extend_from_slice(b"first");
        let address = buffer.as_ptr();
        let last = V::Bytes(b"last".to_vec());
        let Some(V::Bytes(joined)) =
            concat(vec![Cow::Owned(V::Bytes(buffer)), Cow::Borrowed(&last)])
        else {
            panic!("concatenated bytes are bytes");
        };
        assert_eq!((&joined[..], joined.as_ptr()), (&b"firstlast"[..], address));
    }
}
