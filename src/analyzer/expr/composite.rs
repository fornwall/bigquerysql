use super::*;
use crate::analyzer::expr::name::implicit_field_name;
use crate::analyzer::types::{
    Arg, no_supertype_of_measures, resolve_constructor_array_type, resolve_constructor_struct_type,
    unify_args,
};

impl Analyzer<'_> {
    pub(super) fn resolve_array_constructor(
        &mut self,
        declared_type: Option<&ast::Type>,
        elements: &[ast::Expr],
        span: Span,
        scope: &Scope,
    ) -> Result<r::Expr> {
        let declared_element = declared_type
            .map(|t| resolve_constructor_array_type(t, self.src))
            .transpose()?;

        let mut has_explicit_type = declared_element.is_some();
        let mut resolved: Vec<r::Expr> = Vec::with_capacity(elements.len());
        for element in elements {
            let e = self.resolve_expr(element, scope)?;
            has_explicit_type |= literal_is_explicit(&e);
            resolved.push(e);
        }
        let mut types = resolved.iter().map(r::Expr::ty);
        if let Some(at) = types.position(|ty| matches!(ty, Type::Array(_))) {
            let ty = resolved[at].ty();
            return Err(mismatch!(
                elements[at].span(),
                "Cannot construct array with element type {ty:#} because nested arrays are not \
                 supported"
            ));
        }

        let common_type = || unify_args(resolved.iter().map(Arg::of).collect());
        let Some(element_ty) = declared_element.or_else(common_type) else {
            let explanation = no_supertype_of_measures(resolved.iter().map(r::Expr::ty));
            let types = functions::argument_type_set(&mut resolved.iter().map(Arg::of));
            reject!(
                span,
                "Array elements of types {types} do not have a common supertype{explanation}"
            );
        };

        let coerce = |(e, element): (r::Expr, &ast::Expr)| {
            let at = Some(element.span());
            match declared_type {
                Some(_) => self.coerce_expr_to_type(e, &element_ty, at, &|target, found| {
                    format!("Array element type {found} does not coerce to {target}")
                }),
                None => add_cast_or_convert_literal(e, &element_ty, self.fold_env(), at),
            }
        };
        let args = resolved.into_iter().zip(elements).map(coerce);
        let args: Vec<r::Expr> = args.collect::<Result<_>>()?;

        if let Some(at) = args.iter().position(|arg| arg.ty().contains_measure()) {
            let types: Vec<_> = args.iter().map(|arg| arg.ty().short_type_name()).collect();
            let (types, number, found) = (types.join(", "), at + 1, &types[at]);
            return Err(mismatch!(
                span,
                "No matching signature for operator ARRAY[...]\n  Argument types: {types}\n  \
                 Signature: [T1, ...][]\n    Argument {number}: expected T1, found {found}: which \
                 is not allowed for ANY arguments"
            ));
        }

        if let Some(values) = literal_values(&args) {
            let (values, ty) = (r::Value::Array(values), Type::Array(element_ty.into()));
            return Ok(r::Expr::literal_with(values, ty, has_explicit_type));
        }
        let spans = elements.iter().map(|element| Some(element.span()));
        let spans = ArgumentSpans::Each(spans.collect());
        self.resolve_operator(BuiltinFunction::InternalMakeArray, args, spans, span)
    }

    pub(super) fn resolve_struct_constructor(
        &mut self,
        constructor: &ast::Expr,
        scope: &Scope,
    ) -> Result<r::Expr> {
        let (declared_type, named, args): (_, _, Vec<_>) = match constructor {
            ast::Expr::StructConstructorWithParens { fields, .. } => {
                let args = fields.iter().map(|field| (field, None));
                (None, false, args.collect())
            }
            ast::Expr::StructConstructorWithKeyword { ty, args, .. } => {
                let args = args.iter().map(|arg| (&arg.expr, arg.alias.as_ref()));
                (ty.as_deref(), true, args.collect())
            }
            _ => unreachable!("only these construct a STRUCT"),
        };
        let declared_fields = declared_type
            .map(|t| resolve_constructor_struct_type(t, self.src))
            .transpose()?;
        if let (Some(fields), Some(t)) = (&declared_fields, declared_type)
            && fields.len() != args.len()
        {
            let (declared, given) = (fields.len(), args.len());
            return Err(mismatch!(
                t.span,
                "STRUCT type has {declared} fields but constructor call has {given} fields"
            ));
        }

        let mut exprs: Vec<r::Expr> = Vec::with_capacity(args.len());
        let mut inferred_fields: Vec<StructField> = Vec::with_capacity(args.len());
        for (i, &(arg, alias)) in args.iter().enumerate() {
            let mut e = self.resolve_expr(arg, scope)?;
            match declared_fields.as_ref().map(|fields| &fields[i].ty) {
                Some(target) => {
                    let number = i + 1;
                    e =
                        self.coerce_expr_to_type(e, target, Some(arg.span()), &|target, found| {
                            format!(
                                "Struct field {number} has type {found} which does not coerce to \
                             {target}"
                            )
                        })?;
                    let literal = &mut e;
                    if let r::Expr::Literal {
                        has_explicit_type, ..
                    } = literal
                    {
                        *has_explicit_type = true;
                    }
                    if let Some(alias) = alias {
                        reject!(
                            alias.name.span,
                            "STRUCT constructors cannot specify both an explicit type and field \
                             names with AS"
                        );
                    }
                }
                None => inferred_fields.push(StructField {
                    name: (alias.map(|alias| &alias.name))
                        .or_else(|| implicit_field_name(arg).filter(|_| named))
                        .map(|name| name.name.to_string()),
                    ty: e.ty().clone(),
                }),
            }
            exprs.push(e);
        }

        let ty = Type::Struct(declared_fields.unwrap_or(inferred_fields).into());
        if let Some((values, is_explicit)) = struct_literal_values(&exprs, declared_type.is_some())
        {
            let values = r::Value::Struct(values);
            return Ok(r::Expr::literal_with(values, ty, is_explicit));
        }
        let field_spans = args.iter().map(|(arg, _)| arg.span()).collect();
        let start = constructor.span().start;
        self.struct_field_spans.insert(start, field_spans);
        Ok(r::Expr::MakeStruct { fields: exprs, ty })
    }

    pub(super) fn resolve_subscript(
        &mut self,
        base: r::Expr,
        position: &ast::Expr,
        bracket_loc: Span,
        span: Span,
        scope: &Scope,
    ) -> Result<r::Expr> {
        if let ast::Expr::FunctionCall(call) = position
            && let Some((element, args @ [_])) = subscript_call(position)
            && is_accessor(element)
        {
            CallArguments::new(None, args).reject_alias(&call.name)?;
        }
        match base.ty() {
            Type::Struct(fields) => {
                let fields = Arc::clone(fields);
                self.resolve_struct_subscript(base, &fields, position, scope)
            }
            Type::Array(_) => self.resolve_array_element(base, position, span, scope),
            _ => self.resolve_non_array_subscript(base, position, bracket_loc, span, scope),
        }
    }

    pub(super) fn resolve_array_element(
        &mut self,
        base: r::Expr,
        position: &ast::Expr,
        span: Span,
        scope: &Scope,
    ) -> Result<r::Expr> {
        if let Some((name, [key])) = subscript_call(position)
            && is_map_accessor(name)
        {
            self.resolve_expr(key, scope)?;
            let ty = base.ty();
            return Err(mismatch!(
                position.span(),
                "Only proto maps can be accessed using KEY or SAFE_KEY; tried to use map accessor \
                 on {ty:#}"
            ));
        }
        let named_position = subscript_call(position).and_then(|(name, args)| match args {
            [arg] => Some((name, element_function(name)?, arg)),
            _ => None,
        });
        let offset = BuiltinFunction::InternalArrayAtOffset;
        let (name, function, arg) = named_position.unwrap_or(("OFFSET", offset, position));
        let pos = self.resolve_expr(arg, scope)?;
        let pos = self.coerce_expr_to_type(pos, &Type::Int64, Some(arg.span()), &|_, found| {
            format!("Array position in [] must be coercible to INT64 type, but has type {found}")
        })?;
        if !matches!(base.ty(), Type::Array(_)) {
            let (name, found) = (name.to_upper(), base.ty());
            return Err(mismatch!(
                span,
                "No matching signature for operator ARRAY[{name}()]\n  Argument types: {found:#}, \
                 INT64\n  Signature: ARRAY<T1>[{name}(INT64)]\n    Argument 1: expected array \
                 type but found {found:#}"
            ));
        }
        let args = vec![base, pos];
        self.resolve_operator(function, args, ArgumentSpans::UNKNOWN, position.span())
    }

    fn resolve_struct_subscript(
        &mut self,
        base: r::Expr,
        fields: &[StructField],
        position: &ast::Expr,
        scope: &Scope,
    ) -> Result<r::Expr> {
        let at = position.span();
        let must_be_wrapped = || {
            let message = "Field access must be OFFSET, SAFE_OFFSET, ORDINAL or SAFE_ORDINAL.";
            Err(invalid!(at, "{message}"))
        };
        let (name, arg) = match subscript_call(position) {
            Some((name, [arg])) => (Some(name), arg),
            Some((name, _)) => {
                reject!(
                    at,
                    "Subscript access using [{name}()] on structs only supports one argument"
                )
            }
            None if matches!(position, ast::Expr::FunctionCall(_)) => return must_be_wrapped(),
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
            Some(_) => return must_be_wrapped(),
        };
        let Some(r::Value::Int64(position_value)) = resolved.as_literal() else {
            reject!(
                at,
                "Field element access is only supported for literal integer positions"
            );
        };
        let field = usize::try_from(position_value.wrapping_sub(starting_position)).ok();
        let field = field.and_then(|index| Some((index, fields.get(index)?)));
        let Some((field_idx, field)) = field else {
            let ty = base.ty().debug_string();
            reject!(
                at,
                "Field {position_name} {position_value} is out of bounds in {ty}"
            );
        };
        Ok(r::Expr::GetStructField {
            expr: Box::new(base),
            field_idx,
            ty: field.ty.clone(),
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
        let ty = base.ty();
        let arg = match call {
            Some((_, [arg])) => arg,
            Some((name, _)) => reject!(
                position.span(),
                "Subscript access using [{name}()] on value of type {ty:#} only support one argument"
            ),
            None => position,
        };
        let pos = self.resolve_expr(arg, scope)?;
        if let Some((name, _)) = call {
            reject!(
                bracket_loc,
                "Subscript access using [{name}()] is not supported on values of type {ty:#}"
            );
        }
        let spans = ArgumentSpans::Each(vec![None, Some(arg.span())]);
        let function = BuiltinFunction::InternalSubscript;
        self.resolve_operator(function, vec![base, pos], spans, span)
    }
}

fn literal_values(exprs: &[r::Expr]) -> Option<Vec<r::Value>> {
    exprs.iter().map(|e| e.as_literal().cloned()).collect()
}

fn literal_is_explicit(e: &r::Expr) -> bool {
    e.as_literal().is_some() && !types::is_literal(e)
}

fn struct_literal_values(
    exprs: &[r::Expr],
    has_declared_type: bool,
) -> Option<(Vec<r::Value>, bool)> {
    let values = literal_values(exprs)?;
    let is_explicit = has_declared_type || exprs.first().is_some_and(literal_is_explicit);
    let is_like_first = |e| !is_untyped_null(e) && literal_is_explicit(e) == is_explicit;
    (has_declared_type || exprs.iter().all(is_like_first)).then_some((values, is_explicit))
}

/// The function that `name` in a subscript such as `a[OFFSET(0)]` stands for.
pub(super) fn element_function(name: &str) -> Option<BuiltinFunction> {
    let functions = [
        ("offset", BuiltinFunction::InternalArrayAtOffset),
        ("ordinal", BuiltinFunction::InternalArrayAtOrdinal),
        ("safe_offset", BuiltinFunction::InternalSafeArrayAtOffset),
        ("safe_ordinal", BuiltinFunction::InternalSafeArrayAtOrdinal),
    ];
    let mut functions = functions.into_iter();
    functions.find_map(|(accessor, function)| accessor.eq_ignore_case(name).then_some(function))
}

/// Whether `name` says in `base[name(position)]` how to read the position.
fn is_accessor(name: &str) -> bool {
    element_function(name).is_some() || is_map_accessor(name)
}

/// GoogleSQL reads an entry of a map with these.
pub(super) fn is_map_accessor(name: &str) -> bool {
    name.eq_ignore_case("key") || name.eq_ignore_case("safe_key")
}

fn subscript_call(position: &ast::Expr) -> Option<(&str, &[ast::Expr])> {
    let ast::Expr::FunctionCall(ast::FunctionCall {
        name,
        chained_base: None,
        args,
        distinct: false,
        modifiers: None,
        hint: None,
        ..
    }) = position
    else {
        return None;
    };
    match &name.names[..] {
        [name] => Some((name.as_str(), args)),
        _ => None,
    }
}
