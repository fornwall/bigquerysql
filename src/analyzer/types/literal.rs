use crate::function::{BuiltinFunction, Function};
use crate::resolved as r;
use crate::types::Type;

pub(in crate::analyzer) fn lit(value: r::Value, ty: Type) -> r::Expr {
    r::Expr::Literal {
        value,
        ty,
        has_explicit_type: false,
        float_literal_id: r::FloatLiteralId::default(),
    }
}

pub(in crate::analyzer) fn explicit_lit(value: r::Value, ty: Type) -> r::Expr {
    r::Expr::Literal {
        value,
        ty,
        has_explicit_type: true,
        float_literal_id: r::FloatLiteralId::default(),
    }
}

pub(in crate::analyzer) fn float_lit(value: f64, float_literal_id: r::FloatLiteralId) -> r::Expr {
    r::Expr::Literal {
        value: r::Value::Float64(value),
        ty: Type::Float64,
        has_explicit_type: false,
        float_literal_id,
    }
}

pub(in crate::analyzer) fn is_untyped_null(e: &r::Expr) -> bool {
    matches!(
        e,
        r::Expr::Literal {
            value: r::Value::Null,
            has_explicit_type: false,
            ..
        }
    )
}

pub(in crate::analyzer) fn is_untyped_empty_array(e: &r::Expr) -> bool {
    matches!(
        e,
        r::Expr::Literal {
            value: r::Value::Array(elements),
            has_explicit_type: false,
            ..
        } if elements.is_empty()
    )
}

pub(in crate::analyzer) fn is_error_call(e: &r::Expr) -> bool {
    matches!(
        e,
        r::Expr::FunctionCall {
            function: Function::Builtin(BuiltinFunction::Error),
            ..
        }
    )
}

pub(in crate::analyzer) fn is_untyped_parameter(e: &r::Expr) -> bool {
    matches!(
        e,
        r::Expr::Parameter {
            declaration: r::ParameterDeclaration::UndeclaredUntyped(_),
            ..
        }
    )
}

pub(in crate::analyzer) fn is_untyped_null_argument(e: &r::Expr) -> bool {
    is_untyped_null(e) || is_error_call(e)
}

pub(in crate::analyzer) fn is_untyped_argument(e: &r::Expr) -> bool {
    is_untyped_null_argument(e) || is_untyped_parameter(e)
}

pub(in crate::analyzer) fn retype_error_call(
    mut e: r::Expr,
    target: &Type,
    return_null_on_error: bool,
) -> r::Expr {
    let r::Expr::FunctionCall { ty, .. } = &mut e else {
        panic!("caller verified this is an ERROR() call");
    };
    *ty = target.clone();
    r::Expr::Cast {
        collation: Default::default(),
        expr: Box::new(e),
        ty: target.clone(),
        return_null_on_error,
        format: None,
    }
}

pub(in crate::analyzer) fn collapse_explicit_literal_struct(
    fields: Vec<r::Expr>,
    ty: Type,
) -> r::Expr {
    let values: Option<Vec<r::Value>> = fields
        .iter()
        .map(|e| match e {
            r::Expr::Literal {
                value,
                has_explicit_type: true,
                ..
            } => Some(value.clone()),
            _ => None,
        })
        .collect();
    match values {
        Some(values) => explicit_lit(r::Value::Struct(values), ty),
        None => r::Expr::MakeStruct { fields, ty },
    }
}

pub(in crate::analyzer) fn coerces_by_value(e: &r::Expr) -> bool {
    is_literal(e) || is_query_parameter(e)
}

fn is_query_parameter(e: &r::Expr) -> bool {
    matches!(e, r::Expr::Parameter { .. })
}

pub(crate) fn is_literal(e: &r::Expr) -> bool {
    matches!(
        e,
        r::Expr::Literal {
            has_explicit_type: false,
            ..
        }
    )
}

pub(crate) fn is_string_literal(e: &r::Expr) -> bool {
    is_literal(e) && *e.ty() == Type::String
}
