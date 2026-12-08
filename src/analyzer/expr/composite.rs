use crate::analyzer::expr::name::implicit_field_name;
use crate::analyzer::expr::{written_span, written_spans};
use crate::analyzer::types::{
    CoercionMode, add_cast_or_convert_literal, implicitly_coerces_to, is_untyped_null,
    resolve_constructor_array_type, resolve_constructor_struct_type, unify_operands,
};
use crate::analyzer::{Analyzer, Scope, functions};
use crate::ast;
use crate::error::{AnalysisKind, Error, Result, Span};
use crate::function::BuiltinFunction;
use crate::resolved as r;
use crate::types::Type;
use std::sync::Arc;

struct StructArg<'a> {
    expr: &'a ast::Expr,
    alias: Option<&'a ast::Identifier>,
}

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
        self.resolve_array_element(base, position, bracket_loc, span, scope)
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
        written: Option<&ast::Type>,
        elements: &[ast::Expr],
        span: crate::Span,
        scope: &Scope,
    ) -> Result<r::Expr> {
        let written_element = written
            .map(|t| resolve_constructor_array_type(t, self.catalog, self.src))
            .transpose()?;

        let mut has_explicit_type = written_element.is_some();
        let mut resolved: Vec<r::Expr> = Vec::with_capacity(elements.len());
        for ast_e in elements {
            let e = self.resolve_expr(ast_e, scope)?;
            if matches!(e.ty(), Type::Array(_)) {
                return Err(Error::type_mismatch(
                    Some(written_span(ast_e)),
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

        let element_ty = match written_element {
            Some(ty) => ty,
            None => {
                let operands: Vec<&r::Expr> = resolved.iter().collect();
                let Some(ty) = unify_operands(&operands)? else {
                    let explanation = if operands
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
                            functions::argument_type_set(&operands)
                        ),
                    ));
                };
                ty
            }
        };

        let mut args: Vec<r::Expr> = Vec::with_capacity(resolved.len());
        for (e, ast_e) in resolved.into_iter().zip(elements) {
            let coerced = match written {
                Some(_) => self.coerce_expr_to_type(
                    e,
                    &element_ty,
                    CoercionMode::ImplicitCoercion,
                    Some(written_span(ast_e)),
                    AnalysisKind::TypeMismatch,
                    &|target, found| {
                        format!("Array element type {found} does not coerce to {target}")
                    },
                )?,
                None => add_cast_or_convert_literal(
                    e,
                    &element_ty,
                    self.fold_env(),
                    Some(written_span(ast_e)),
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
                let written = args.first().map_or(&element_ty, r::Expr::ty);
                let ty = Type::Array(Arc::new(written.clone()));
                let elements = r::SignatureArgument::repeated(written.clone(), args.len());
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
        let args: Vec<StructArg<'_>> = fields
            .iter()
            .map(|expr| StructArg { expr, alias: None })
            .collect();
        self.resolve_struct_constructor(None, &args, false, span, scope)
    }

    pub(super) fn resolve_struct_constructor_with_keyword(
        &mut self,
        ty: Option<&ast::Type>,
        args: &[ast::StructConstructorArg],
        span: Span,
        scope: &Scope,
    ) -> Result<r::Expr> {
        let args: Vec<StructArg<'_>> = args
            .iter()
            .map(|a| StructArg {
                expr: &a.expr,
                alias: a.alias.as_ref().map(|alias| &alias.name),
            })
            .collect();
        self.resolve_struct_constructor(ty, &args, true, span, scope)
    }

    fn resolve_struct_constructor(
        &mut self,
        written: Option<&ast::Type>,
        args: &[StructArg<'_>],
        named: bool,
        span: Span,
        scope: &Scope,
    ) -> Result<r::Expr> {
        let written_fields = written
            .map(|t| resolve_constructor_struct_type(t, self.catalog, self.src))
            .transpose()?;
        if let (Some(fields), Some(t)) = (&written_fields, written)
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
        for (i, arg) in args.iter().enumerate() {
            let mut e = self.resolve_expr(arg.expr, scope)?;
            match written_fields.as_ref().map(|fields| &fields[i].ty) {
                Some(target) => {
                    if !e.ty().equals(target) {
                        if !implicitly_coerces_to(&e, target)? {
                            return Err(Error::type_mismatch(
                                Some(written_span(arg.expr)),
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
                            Some(written_span(arg.expr)),
                        )?;
                    }
                    if let r::Expr::Literal {
                        value,
                        ty,
                        float_literal_id,
                        ..
                    } = e
                    {
                        e = r::Expr::Literal {
                            value,
                            ty,
                            has_explicit_type: true,
                            float_literal_id,
                        };
                    }
                    if let Some(alias) = arg.alias {
                        return Err(Error::invalid_clause(
                            Some(alias.span),
                            "STRUCT constructors cannot specify both an explicit type and field \
                             names with AS",
                        ));
                    }
                }
                None => inferred_fields.push(crate::types::StructField {
                    name: named
                        .then(|| {
                            arg.alias
                                .map(|a| a.name.clone())
                                .or_else(|| implicit_field_name(arg.expr).map(str::to_owned))
                        })
                        .flatten(),
                    ty: e.ty().clone(),
                }),
            }
            exprs.push(e);
        }

        let ty = Type::Struct(
            match written_fields {
                Some(fields) => fields,
                None => inferred_fields,
            }
            .into(),
        );
        match struct_literal_values(&exprs, written.is_some()) {
            Some((values, has_explicit_type)) => Ok(r::Expr::Literal {
                value: r::Value::Struct(values),
                ty,
                has_explicit_type,
                float_literal_id: r::FloatLiteralId::default(),
            }),
            None => {
                self.struct_field_spans
                    .insert(span.start, written_spans(args.iter().map(|arg| arg.expr)));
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
        if let Type::Struct(fields) = base.ty() {
            let fields = Arc::clone(fields);
            return self.resolve_struct_subscript(base, &fields, position, scope);
        }
        let Type::Array(element_ty) = base.ty().clone() else {
            return self.resolve_non_array_subscript(base, position, bracket_loc, span, scope);
        };
        let (wrapper, arg) = match position_wrapper(position) {
            Some(wrapped) => wrapped,
            None => (PositionWrapper::Offset, position),
        };
        let pos = self.resolve_expr(arg, scope)?;
        if matches!(wrapper, PositionWrapper::Key | PositionWrapper::SafeKey) {
            return Err(Error::type_mismatch(
                Some(position.span()),
                format!(
                    "Only proto maps can be accessed using KEY or SAFE_KEY; tried to use map accessor on {}",
                    base.ty().short_type_name()
                ),
            ));
        }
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
            wrapper.builtin(),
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
        let call = subscript_wrapper_call(position);
        if call.is_none() && matches!(position, ast::Expr::FunctionCall { .. }) {
            return Err(must_be_wrapped());
        }
        let (written, arg) = match call {
            Some((written, args)) => {
                let [arg] = args else {
                    return Err(Error::invalid_clause_argument(
                        Some(position.span()),
                        format!(
                            "Subscript access using [{written}()] on structs only supports one \
                             argument"
                        ),
                    ));
                };
                (Some(written), arg)
            }
            None => (None, position),
        };
        let resolved = self.resolve_expr(arg, scope)?;
        let (starting_position, position_name) = match written.map(wrapper_from_name) {
            None | Some(Some(PositionWrapper::Offset | PositionWrapper::SafeOffset)) => {
                (0, "offset")
            }
            Some(Some(PositionWrapper::Ordinal | PositionWrapper::SafeOrdinal)) => (1, "ordinal"),
            Some(Some(PositionWrapper::Key | PositionWrapper::SafeKey) | None) => {
                return Err(must_be_wrapped());
            }
        };
        let r::Expr::Literal {
            value: r::Value::Int64(written),
            ..
        } = &resolved
        else {
            return Err(Error::invalid_clause_argument(
                Some(position.span()),
                "Field element access is only supported for literal integer positions",
            ));
        };
        let field_idx = written.wrapping_sub(starting_position);
        let (field_idx, field) = usize::try_from(field_idx)
            .ok()
            .and_then(|i| fields.get(i).map(|f| (i, f)))
            .ok_or_else(|| out_of_bounds(position_name, *written, &base, position.span()))?;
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
        let wrapper = subscript_wrapper_call(position)
            .filter(|(written, _)| wrapper_from_name(written).is_some());
        let arg = match wrapper {
            Some((written, args)) => {
                let [arg] = args else {
                    return Err(Error::invalid_clause_argument(
                        Some(position.span()),
                        format!(
                            "Subscript access using [{written}()] on value of type {} only \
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
        if let Some((written, _)) = wrapper {
            return Err(Error::no_matching_signature(
                Some(bracket_loc),
                format!(
                    "Subscript access using [{written}()] is not supported on values of type {}",
                    base.ty().short_type_name()
                ),
            ));
        }
        let position_span = arg.unparenthesized().span();
        self.resolve_operator(
            BuiltinFunction::InternalSubscript,
            vec![base, pos],
            &|index| (index == 1).then_some(position_span),
            span,
        )
    }
}

fn out_of_bounds(position_name: &str, written: i64, base: &r::Expr, span: Span) -> Error {
    Error::invalid_clause_argument(
        Some(span),
        format!(
            "Field {position_name} {written} is out of bounds in {}",
            base.ty().debug_string()
        ),
    )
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

fn struct_literal_values(exprs: &[r::Expr], written: bool) -> Option<(Vec<r::Value>, bool)> {
    let values = literal_values(exprs)?;
    if written {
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

#[derive(Clone, Copy)]
enum PositionWrapper {
    Offset,
    Ordinal,
    SafeOffset,
    SafeOrdinal,
    Key,
    SafeKey,
}

impl PositionWrapper {
    const fn builtin(self) -> BuiltinFunction {
        match self {
            Self::Offset => BuiltinFunction::InternalArrayAtOffset,
            Self::Ordinal => BuiltinFunction::InternalArrayAtOrdinal,
            Self::SafeOffset => BuiltinFunction::InternalSafeArrayAtOffset,
            Self::SafeOrdinal => BuiltinFunction::InternalSafeArrayAtOrdinal,
            Self::Key => BuiltinFunction::InternalProtoMapAtKey,
            Self::SafeKey => BuiltinFunction::InternalSafeProtoMapAtKey,
        }
    }
}

fn wrapper_from_name(name: &str) -> Option<PositionWrapper> {
    Some(match crate::ascii::lower(name).as_str() {
        "offset" => PositionWrapper::Offset,
        "ordinal" => PositionWrapper::Ordinal,
        "safe_offset" => PositionWrapper::SafeOffset,
        "safe_ordinal" => PositionWrapper::SafeOrdinal,
        "key" => PositionWrapper::Key,
        "safe_key" => PositionWrapper::SafeKey,
        _ => return None,
    })
}

fn position_wrapper(position: &ast::Expr) -> Option<(PositionWrapper, &ast::Expr)> {
    let (written, args) = subscript_wrapper_call(position)?;
    let [arg] = args else { return None };
    Some((wrapper_from_name(written)?, arg))
}

fn subscript_wrapper_call(position: &ast::Expr) -> Option<(&str, &[ast::Expr])> {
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
