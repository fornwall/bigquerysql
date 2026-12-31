use super::*;

/// The value of a literal that the SQL gives no type of its own.
pub(crate) fn literal_value(e: &r::Expr) -> Option<&r::Value> {
    match e {
        r::Expr::Literal {
            value,
            has_explicit_type: false,
            ..
        } => Some(value),
        _ => None,
    }
}

pub(crate) fn is_literal(e: &r::Expr) -> bool {
    literal_value(e).is_some()
}

pub(crate) fn is_string_literal(e: &r::Expr) -> bool {
    is_literal(e) && *e.ty() == Type::String
}

pub(crate) fn is_untyped_null(e: &r::Expr) -> bool {
    matches!(literal_value(e), Some(r::Value::Null))
}

pub(crate) fn is_untyped_empty_array(e: &r::Expr) -> bool {
    matches!(literal_value(e), Some(r::Value::Array(elements)) if elements.is_empty())
}

pub(crate) fn is_error_call(e: &r::Expr) -> bool {
    matches!(e.as_builtin_call(), Some((BuiltinFunction::Error, _)))
}

pub(crate) fn is_untyped_parameter(e: &r::Expr) -> bool {
    matches!(
        e,
        r::Expr::Parameter {
            declaration: r::ParameterDeclaration::UndeclaredUntyped(_),
            ..
        }
    )
}

pub(crate) fn is_untyped_null_argument(e: &r::Expr) -> bool {
    is_untyped_null(e) || is_error_call(e)
}

pub(crate) fn is_untyped_argument(e: &r::Expr) -> bool {
    is_untyped_null_argument(e) || is_untyped_parameter(e)
}

/// Whether something other than `e` decides its type.
pub(crate) fn is_untyped(e: &r::Expr) -> bool {
    is_untyped_argument(e) || is_untyped_empty_array(e)
}

pub(crate) fn retype_error_call(
    mut e: r::Expr,
    target: &Type,
    return_null_on_error: bool,
) -> r::Expr {
    let r::Expr::FunctionCall { ty, .. } = &mut e else {
        panic!("caller verified this is an ERROR() call");
    };
    *ty = target.clone();
    r::Expr::Cast {
        type_parameters: Default::default(),
        collation: Default::default(),
        expr: Box::new(e),
        ty: target.clone(),
        return_null_on_error,
        format: None,
    }
}

pub(crate) fn collapse_explicit_literal_struct(fields: Vec<r::Expr>, ty: Type) -> r::Expr {
    let values: Option<Vec<r::Value>> = fields
        .iter()
        .map(|e| e.as_literal().filter(|_| !is_literal(e)).cloned())
        .collect();
    match values {
        Some(values) => r::Expr::typed_literal(r::Value::Struct(values), ty),
        None => r::Expr::MakeStruct { fields, ty },
    }
}
