use crate::analyzer::expr::name::implicit_field_name;
use crate::analyzer::types::{
    Arg, CoercionMode, add_cast_or_convert_literal, implicitly_coerces_to, is_untyped_null,
    resolve_constructor_array_type, resolve_constructor_struct_type, unify_args,
};
use crate::analyzer::{Analyzer, Scope, functions};
use crate::ascii::EqIgnoreCase as _;
use crate::ast;
use crate::error::{AnalysisKind, Error, Result, Span};
use crate::function::BuiltinFunction;
use crate::resolved as r;
use crate::types::Type;
use std::sync::Arc;

impl Analyzer<'_> {
    pub(super) fn resolve_array_element_expr(
        &mut self,
        array: &ast::Expr,
        position: &ast::Expr,
        bracket_loc: Span,
        span: Span,
        scope: &Scope,
    ) -> Result<r::Expr> {
        let base = self.resolve_expr(array, scope)?;
        self.resolve_array_element(base, position.unparenthesized(), bracket_loc, span, scope)
    }

    pub(super) fn resolve_field_access_expr(
        &mut self,
        expr: &ast::Expr,
        name: &ast::Identifier,
        scope: &Scope,
    ) -> Result<r::Expr> {
        let base = self.resolve_expr(expr, scope)?;
        self.resolve_field_access(base, name)
    }

    pub(super) fn resolve_array_constructor(
        &mut self,
        declared_type: Option<&ast::Type>,
        elements: &[ast::Expr],
        span: Span,
        scope: &Scope,
    ) -> Result<r::Expr> {
        let declared_element = declared_type
            .map(|t| resolve_constructor_array_type(t, self.catalog, self.src))
            .transpose()?;

        let mut has_explicit_type = declared_element.is_some();
        let mut resolved: Vec<r::Expr> = Vec::with_capacity(elements.len());
        for element in elements {
            let e = self.resolve_expr(element, scope)?;
            if matches!(e.ty(), Type::Array(_)) {
                return Err(Error::type_mismatch(
                    Some(element.span()),
                    format!(
                        "Cannot construct array with element type {} because nested arrays are not supported",
                        e.ty().short_type_name()
                    ),
                ));
            }
            if literal_is_explicit(&e) {
                has_explicit_type = true;
            }
            resolved.push(e);
        }

        let element_ty = match declared_element {
            Some(ty) => ty,
            None => {
                let Some(ty) = unify_args(resolved.iter().map(Arg::of)) else {
                    let explanation = if resolved
                        .iter()
                        .any(|operand| matches!(operand.ty(), Type::Measure(_)))
                    {
                        "; each MEASURE type is unique and does not coerce to other MEASURE types"
                    } else {
                        ""
                    };
                    return Err(Error::no_common_supertype(
                        Some(span),
                        format!(
                            "Array elements of types {} do not have a common supertype{explanation}",
                            functions::argument_type_set(&resolved)
                        ),
                    ));
                };
                ty
            }
        };

        let mut args: Vec<r::Expr> = Vec::with_capacity(resolved.len());
        for (e, element) in resolved.into_iter().zip(elements) {
            let coerced = match declared_type {
                Some(_) => self.coerce_expr_to_type(
                    e,
                    &element_ty,
                    CoercionMode::ImplicitCoercion,
                    Some(element.span()),
                    AnalysisKind::TypeMismatch,
                    &|target, found| {
                        format!("Array element type {found} does not coerce to {target}")
                    },
                )?,
                None => add_cast_or_convert_literal(
                    e,
                    &element_ty,
                    self.fold_env(),
                    Some(element.span()),
                )?,
            };
            args.push(coerced);
        }

        if let Some((index, arg)) = args
            .iter()
            .enumerate()
            .find(|(_, arg)| arg.ty().contains_measure())
        {
            let types = args
                .iter()
                .map(|arg| arg.ty().short_type_name())
                .collect::<Vec<_>>()
                .join(", ");
            return Err(Error::type_mismatch(
                Some(span),
                format!(
                    "No matching signature for operator ARRAY[...]\n  Argument types: {types}\n  Signature: [T1, ...][]\n    Argument {}: expected T1, found {}: which is not allowed for ANY arguments",
                    index + 1,
                    arg.ty().short_type_name()
                ),
            ));
        }

        let literal_ty = Type::Array(Arc::new(element_ty.clone()));
        match literal_values(&args) {
            Some(values) => Ok(r::Expr::Literal {
                value: r::Value::Array(values),
                ty: literal_ty,
                has_explicit_type,
                float_literal_id: r::FloatLiteralId::default(),
            }),
            None => {
                let element_ty = args.first().map_or(&element_ty, r::Expr::ty).clone();
                let elements = r::SignatureArgument::repeated(element_ty.clone(), args.len());
                let ty = Type::Array(Arc::new(element_ty));
                functions::resolve_synthetic_call(
                    BuiltinFunction::InternalMakeArray,
                    args,
                    ty,
                    "ARRAY[...]",
                    span,
                    Some(vec![elements]),
                )
            }
        }
    }

    pub(super) fn resolve_struct_constructor_with_parens(
        &mut self,
        fields: &[ast::Expr],
        span: Span,
        scope: &Scope,
    ) -> Result<r::Expr> {
        let args: Vec<_> = fields.iter().map(|expr| (expr, None)).collect();
        self.resolve_struct_constructor(None, &args, false, span, scope)
    }

    pub(super) fn resolve_struct_constructor_with_keyword(
        &mut self,
        ty: Option<&ast::Type>,
        args: &[ast::StructConstructorArg],
        span: Span,
        scope: &Scope,
    ) -> Result<r::Expr> {
        let args: Vec<_> = args
            .iter()
            .map(|arg| (&arg.expr, arg.alias.as_ref().map(|alias| &alias.name)))
            .collect();
        self.resolve_struct_constructor(ty, &args, true, span, scope)
    }

    fn resolve_struct_constructor(
        &mut self,
        declared_type: Option<&ast::Type>,
        args: &[(&ast::Expr, Option<&ast::Identifier>)],
        named: bool,
        span: Span,
        scope: &Scope,
    ) -> Result<r::Expr> {
        let declared_fields = declared_type
            .map(|t| resolve_constructor_struct_type(t, self.catalog, self.src))
            .transpose()?;
        if let (Some(fields), Some(t)) = (&declared_fields, declared_type)
            && fields.len() != args.len()
        {
            return Err(Error::type_mismatch(
                Some(t.span),
                format!(
                    "STRUCT type has {} fields but constructor call has {} fields",
                    fields.len(),
                    args.len()
                ),
            ));
        }

        let mut exprs: Vec<r::Expr> = Vec::with_capacity(args.len());
        let mut inferred_fields: Vec<crate::types::StructField> = Vec::with_capacity(args.len());
        for (i, &(arg, alias)) in args.iter().enumerate() {
            let mut e = self.resolve_expr(arg, scope)?;
            match declared_fields.as_ref().map(|fields| &fields[i].ty) {
                Some(target) => {
                    if !e.ty().equals(target) {
                        if !implicitly_coerces_to(&e, target)? {
                            return Err(Error::type_mismatch(
                                Some(arg.span()),
                                format!(
                                    "Struct field {} has type {} which does not coerce to {}",
                                    i + 1,
                                    functions::argument_user_facing_name(&e),
                                    target.short_type_name()
                                ),
                            ));
                        }
                        e = add_cast_or_convert_literal(
                            e,
                            target,
                            self.fold_env(),
                            Some(arg.span()),
                        )?;
                    }
                    if let r::Expr::Literal {
                        has_explicit_type, ..
                    } = &mut e
                    {
                        *has_explicit_type = true;
                    }
                    if let Some(alias) = alias {
                        return Err(Error::invalid_clause(
                            Some(alias.span),
                            "STRUCT constructors cannot specify both an explicit type and field \
                             names with AS",
                        ));
                    }
                }
                None => inferred_fields.push(crate::types::StructField {
                    name: alias
                        .map(|alias| alias.name.as_str())
                        .or_else(|| implicit_field_name(arg).filter(|_| named))
                        .map(str::to_owned),
                    ty: e.ty().clone(),
                }),
            }
            exprs.push(e);
        }

        let ty = Type::Struct(declared_fields.unwrap_or(inferred_fields).into());
        match struct_literal_values(&exprs, declared_type.is_some()) {
            Some((values, has_explicit_type)) => Ok(r::Expr::Literal {
                value: r::Value::Struct(values),
                ty,
                has_explicit_type,
                float_literal_id: r::FloatLiteralId::default(),
            }),
            None => {
                let field_spans = args.iter().map(|(arg, _)| arg.span()).collect();
                self.struct_field_spans.insert(span.start, field_spans);
                Ok(r::Expr::MakeStruct { fields: exprs, ty })
            }
        }
    }

    pub(super) fn resolve_array_element(
        &mut self,
        base: r::Expr,
        position: &ast::Expr,
        bracket_loc: Span,
        span: Span,
        scope: &Scope,
    ) -> Result<r::Expr> {
        if let ast::Expr::FunctionCall { name, .. } = position
            && let Some((element, args @ [_])) = subscript_call(position)
            && is_accessor(element)
        {
            super::CallArguments::new(None, args).reject_alias(name)?;
        }
        if let Type::Struct(fields) = base.ty() {
            let fields = Arc::clone(fields);
            return self.resolve_struct_subscript(base, &fields, position, scope);
        }
        let Type::Array(element_ty) = base.ty().clone() else {
            return self.resolve_non_array_subscript(base, position, bracket_loc, span, scope);
        };
        if let Some((name, [key])) = subscript_call(position)
            && is_map_accessor(name)
        {
            self.resolve_expr(key, scope)?;
            return Err(Error::type_mismatch(
                Some(position.span()),
                format!(
                    "Only proto maps can be accessed using KEY or SAFE_KEY; tried to use map accessor on {}",
                    base.ty().short_type_name()
                ),
            ));
        }
        let named_position = subscript_call(position).and_then(|(name, args)| match args {
            [arg] => Some((element_function(name)?, arg)),
            _ => None,
        });
        let (function, arg) =
            named_position.unwrap_or((BuiltinFunction::InternalArrayAtOffset, position));
        let pos = self.resolve_expr(arg, scope)?;
        let pos = self.coerce_expr_to_type(
            pos,
            &Type::Int64,
            CoercionMode::ImplicitCoercion,
            Some(arg.span()),
            AnalysisKind::TypeMismatch,
            &|_, found| {
                format!(
                    "Array position in [] must be coercible to INT64 type, but has type {found}"
                )
            },
        )?;
        functions::resolve_synthetic_call(
            function,
            vec![base, pos],
            Arc::unwrap_or_clone(element_ty),
            "array subscript",
            position.span(),
            None,
        )
    }

    fn resolve_struct_subscript(
        &mut self,
        base: r::Expr,
        fields: &[crate::types::StructField],
        position: &ast::Expr,
        scope: &Scope,
    ) -> Result<r::Expr> {
        let must_be_wrapped = || {
            Error::invalid_clause_argument(
                Some(position.span()),
                "Field access must be OFFSET, SAFE_OFFSET, ORDINAL or SAFE_ORDINAL.",
            )
        };
        let call = subscript_call(position);
        if call.is_none() && matches!(position, ast::Expr::FunctionCall { .. }) {
            return Err(must_be_wrapped());
        }
        let (name, arg) = match call {
            Some((name, args)) => {
                let [arg] = args else {
                    return Err(Error::invalid_clause_argument(
                        Some(position.span()),
                        format!(
                            "Subscript access using [{name}()] on structs only supports one \
                             argument"
                        ),
                    ));
                };
                (Some(name), arg)
            }
            None => (None, position),
        };
        let resolved = self.resolve_expr(arg, scope)?;
        let (starting_position, position_name) = match name.map(element_function) {
            None
            | Some(Some(
                BuiltinFunction::InternalArrayAtOffset | BuiltinFunction::InternalSafeArrayAtOffset,
            )) => (0, "offset"),
            Some(Some(
                BuiltinFunction::InternalArrayAtOrdinal
                | BuiltinFunction::InternalSafeArrayAtOrdinal,
            )) => (1, "ordinal"),
            Some(_) => return Err(must_be_wrapped()),
        };
        let r::Expr::Literal {
            value: r::Value::Int64(position_value),
            ..
        } = &resolved
        else {
            return Err(Error::invalid_clause_argument(
                Some(position.span()),
                "Field element access is only supported for literal integer positions",
            ));
        };
        let field = usize::try_from(position_value.wrapping_sub(starting_position))
            .ok()
            .and_then(|index| Some((index, fields.get(index)?)));
        let Some((field_idx, field)) = field else {
            return Err(Error::invalid_clause_argument(
                Some(position.span()),
                format!(
                    "Field {position_name} {position_value} is out of bounds in {}",
                    base.ty().debug_string()
                ),
            ));
        };
        Ok(r::Expr::GetStructField {
            expr: Box::new(base),
            field_idx,
            ty: field.ty.clone(),
            field_expr_is_positional: true,
        })
    }

    fn resolve_non_array_subscript(
        &mut self,
        base: r::Expr,
        position: &ast::Expr,
        bracket_loc: Span,
        span: Span,
        scope: &Scope,
    ) -> Result<r::Expr> {
        let call = subscript_call(position).filter(|(name, _)| is_accessor(name));
        let arg = match call {
            Some((name, args)) => {
                let [arg] = args else {
                    return Err(Error::invalid_clause_argument(
                        Some(position.span()),
                        format!(
                            "Subscript access using [{name}()] on value of type {} only \
                             support one argument",
                            base.ty().short_type_name()
                        ),
                    ));
                };
                arg
            }
            None => position,
        };
        let pos = self.resolve_expr(arg, scope)?;
        if let Some((name, _)) = call {
            return Err(Error::no_matching_signature(
                Some(bracket_loc),
                format!(
                    "Subscript access using [{name}()] is not supported on values of type {}",
                    base.ty().short_type_name()
                ),
            ));
        }
        functions::resolve_operator(
            BuiltinFunction::InternalSubscript,
            vec![base, pos],
            &|index| (index == 1).then(|| arg.span()),
            span,
            self.fold_env(),
        )
    }
}

fn literal_values(exprs: &[r::Expr]) -> Option<Vec<r::Value>> {
    exprs
        .iter()
        .map(|e| match e {
            r::Expr::Literal { value, .. } => Some(value.clone()),
            _ => None,
        })
        .collect()
}

fn literal_is_explicit(e: &r::Expr) -> bool {
    matches!(
        e,
        r::Expr::Literal {
            has_explicit_type: true,
            ..
        }
    )
}

fn struct_literal_values(
    exprs: &[r::Expr],
    has_declared_type: bool,
) -> Option<(Vec<r::Value>, bool)> {
    let values = literal_values(exprs)?;
    if has_declared_type {
        return Some((values, true));
    }
    if exprs.iter().any(is_untyped_null) {
        return None;
    }
    let all_explicit = exprs.first().is_some_and(literal_is_explicit);
    if exprs.iter().any(|e| literal_is_explicit(e) != all_explicit) {
        return None;
    }
    Some((values, all_explicit))
}

/// The function that reads the element a subscript names as `name(position)`, as in
/// `a[OFFSET(0)]`.
fn element_function(name: &str) -> Option<BuiltinFunction> {
    Some(match crate::ascii::lower(name).as_str() {
        "offset" => BuiltinFunction::InternalArrayAtOffset,
        "ordinal" => BuiltinFunction::InternalArrayAtOrdinal,
        "safe_offset" => BuiltinFunction::InternalSafeArrayAtOffset,
        "safe_ordinal" => BuiltinFunction::InternalSafeArrayAtOrdinal,
        _ => return None,
    })
}

/// Whether `name` says in `base[name(position)]` how to read the position.
fn is_accessor(name: &str) -> bool {
    element_function(name).is_some() || is_map_accessor(name)
}

/// GoogleSQL reads an entry of a map with these.
fn is_map_accessor(name: &str) -> bool {
    name.eq_ignore_case("key") || name.eq_ignore_case("safe_key")
}

fn subscript_call(position: &ast::Expr) -> Option<(&str, &[ast::Expr])> {
    let ast::Expr::FunctionCall {
        name,
        chained_base,
        args,
        distinct,
        modifiers,
        hint,
        ..
    } = position
    else {
        return None;
    };
    if name.names.len() != 1
        || chained_base.is_some()
        || *distinct
        || modifiers.is_some()
        || hint.is_some()
    {
        return None;
    }
    Some((name.names[0].name.as_str(), args.as_slice()))
}
