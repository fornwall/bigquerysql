use super::fields::field_name_of;
use super::*;
use crate::bigquery::option_setting::{NOT_A_CONSTANT_EXPRESSION, unsupported_function_call};
use crate::bigquery::table_schema::{value_out_of_precision, value_over_maximum_length};
use crate::catalog::ConstantEvaluation;
use crate::encoding::decimal;
use crate::function::{BuiltinFunction, Function};

/// Checks the default value of a declared column against the type of the column.
pub(super) fn declared_column_default(
    column: &r::ColumnDefinition,
    values: &OptionValueChecker<'_>,
) -> Result<()> {
    let Some(default) = &column.default_value else {
        return Ok(());
    };
    column_default(&column.name, &column.type_parameter_tree(), default, values)
}

pub(super) fn altered_column_defaults(
    alter: &r::AlterObjectStmt,
    values: &OptionValueChecker<'_>,
) -> Result<()> {
    for action in &alter.alter_action_list {
        if let r::AlterAction::AlterColumnSetDefault(set) = action {
            let parameters = &set.type_parameters;
            column_default(&set.column, parameters, &set.default_value, values)?;
        }
    }
    Ok(())
}

fn column_default(
    column: &str,
    parameters: &TypeParameterTree,
    default: &r::ColumnDefaultValue,
    values: &OptionValueChecker<'_>,
) -> Result<()> {
    let value = value_of_default(column, default, values)?;
    if let Some(value) = value
        && !calls(&default.checked_expression, Function::is_volatile)
    {
        let ty = default.checked_expression.ty();
        reject_value_if(value_outside_the_type(column, ty, parameters, &value))?;
    }
    Ok(())
}

/// The value of a default of the column named `column`, which must be a constant that a table can
/// store; `None` where the catalog does not evaluate it.
fn value_of_default<'v>(
    column: &str,
    default: &'v r::ColumnDefaultValue,
    values: &OptionValueChecker<'_>,
) -> Result<Option<Cow<'v, r::Value>>> {
    let invalid = |reason: &str| {
        reject_value(format!(
            "Invalid default value expression for column {column}; {reason}"
        ))
    };
    if let Some(reason) =
        unknown_name(default).or_else(|| refused_part(&default.checked_expression))
    {
        return invalid(&reason);
    }
    let value = match default.checked_expression.as_literal() {
        Some(value) => Cow::Borrowed(value),
        None => match values.evaluation(&for_the_user_of_the_check(&default.checked_expression))? {
            ConstantEvaluation::Evaluated(value) => Cow::Owned(value),
            ConstantEvaluation::EvaluationError(error) => return invalid(&error),
            ConstantEvaluation::NotEvaluated => return Ok(None),
        },
    };
    if has_a_null_array_or_element(&value, default.checked_expression.ty()) {
        return invalid(&format!(
            "Default value cannot contain NULL array or array with NULL element. Default value \
             expression: {}",
            default.sql
        ));
    }
    Ok(Some(value))
}

/// `expr` as BigQuery evaluates it to check a default value, which is for a user of its own
/// rather than the one who sends the request.
fn for_the_user_of_the_check(expr: &r::Expr) -> Cow<'_, r::Expr> {
    use r::visit::{NodeMut, VisitableMut as _};
    if !calls(expr, is_session_user) {
        return Cow::Borrowed(expr);
    }
    let mut checked = expr.clone();
    checked.for_each_node_mut(|node| {
        if let NodeMut::Expr(expr) = node
            && matches!(expr, r::Expr::FunctionCall { function, .. } if is_session_user(function))
        {
            **expr = r::Expr::literal(r::Value::String("cloud-dataengine".into()), Type::String);
        }
    });
    Cow::Owned(checked)
}

fn has_a_null_array_or_element(value: &r::Value, ty: &Type) -> bool {
    match (value, ty) {
        (r::Value::Null, _) => matches!(ty, Type::Array(_)),
        (r::Value::Array(values), Type::Array(element)) => values
            .iter()
            .any(|value| *value == r::Value::Null || has_a_null_array_or_element(value, element)),
        (r::Value::Struct(values), Type::Struct(fields)) => (values.iter().zip(fields.iter()))
            .any(|(value, field)| has_a_null_array_or_element(value, &field.ty)),
        _ => false,
    }
}

/// Says which field a value is too long or too large for. BigQuery names the last one, and an ARRAY
/// element by its array.
fn value_outside_the_type(
    path: &str,
    ty: &Type,
    parameters: &TypeParameterTree,
    value: &r::Value,
) -> Option<String> {
    let too_long = |type_name, max: i64, length: usize| {
        let is_over = i64::try_from(length).is_ok_and(|length| length > max);
        is_over.then(|| value_over_maximum_length(type_name, max, length))
    };
    let violation = match (value, ty, parameters.parameters) {
        (r::Value::Struct(values), Type::Struct(fields), _) => {
            let mut fields = fields.iter().zip(values).enumerate().rev();
            return fields.find_map(|(at, (field, value))| {
                let path = format!("{path}.{}", field_name_of(field));
                value_outside_the_type(&path, &field.ty, parameters.child(at), value)
            });
        }
        (r::Value::Array(values), Type::Array(element), _) => {
            let of_element =
                |value| value_outside_the_type(path, element, parameters.child(0), value);
            return values.iter().rev().find_map(of_element);
        }
        (r::Value::String(text), _, TypeParameters::StringLength(max)) => {
            too_long("STRING", max, text.chars().count())
        }
        (r::Value::Bytes(bytes), _, TypeParameters::StringLength(max)) => {
            too_long("BYTES", max, bytes.len())
        }
        (r::Value::Decimal(text), _, TypeParameters::NumericDigits { precision, scale }) => {
            let is_within = decimal::rounds_within(text, precision, scale);
            (!is_within).then(|| value_out_of_precision(ty.external_name(), precision, scale))
        }
        _ => None,
    };
    violation.map(|violation| format!("Field {path}: {violation}"))
}

pub(super) fn added_column_default(column: &r::ColumnDefinition) -> Result<()> {
    let Some(default) = &column.default_value else {
        return Ok(());
    };
    let (field, sql) = (&column.name, &default.sql);
    reject!(
        "Add field with default value to an existing table schema is not supported; Field: \
         {field}. You can achieve the same result by executing the following 3 statements: \n1. \
         ALTER TABLE my_table ADD COLUMN {field}; \n2. ALTER TABLE my_table ALTER COLUMN {field} \
         SET DEFAULT {sql}; \n3. UPDATE my_table SET {field} = {sql} WHERE TRUE; \n"
    );
}

/// Why a default value cannot name what it does: where BigQuery evaluates one, it knows neither
/// the functions of a request nor its variables.
fn unknown_name(default: &r::ColumnDefaultValue) -> Option<String> {
    use crate::ast::visit::{Node, Visitable as _};
    let mut variables = Vec::new();
    let mut names_another = false;
    for node in r::visit::Node::Expr(&default.checked_expression).descendants() {
        match node.as_expr() {
            Some(r::Expr::Constant { constant }) => variables.push(&constant.name),
            Some(r::Expr::SystemVariable { .. }) => names_another = true,
            Some(r::Expr::FunctionCall { function, .. }) => {
                names_another |= matches!(function, Function::UserDefined(_));
            }
            _ => {}
        }
    }
    if variables.is_empty() && !names_another {
        return None;
    }
    let written = crate::parser::parse_expression(&default.sql).ok()?;
    written.as_node().descendants().find_map(|node| match node {
        Node::Expr(ast::Expr::FunctionCall { name, .. }) => {
            let names = name.name_strs();
            let called = match names.as_slice() {
                [safe, called @ ..] if safe.eq_ignore_case("SAFE") && !called.is_empty() => called,
                names => names,
            };
            let is_unknown = BuiltinFunction::lookup(called).is_none();
            is_unknown.then(|| format!("Function not found: {}", name.span.text(&default.sql)))
        }
        Node::Expr(ast::Expr::Path(path)) => {
            let name = &path.names.first()?.name;
            let is_variable = variables
                .iter()
                .any(|variable| variable.eq_ignore_case(name));
            is_variable.then(|| format!("Unrecognized name: {name}"))
        }
        Node::Expr(ast::Expr::SystemVariable { path, .. }) => {
            Some(format!("Unrecognized name: @@{}", path.names.first()?.name))
        }
        _ => None,
    })
}

/// Why the first part of `expr` that a default value may not have is refused. A call and WITH come
/// before what is in them, a subquery after what is compared with it.
fn refused_part(expr: &r::Expr) -> Option<String> {
    match expr {
        r::Expr::Cast { expr, format, .. } => refused_part(expr).or_else(|| {
            let cast = format.as_deref()?;
            refused_part(&cast.format).or_else(|| refused_part(cast.time_zone.as_ref()?))
        }),
        r::Expr::MakeStruct { fields, .. } => fields.iter().find_map(refused_part),
        r::Expr::GetStructField { expr, .. } | r::Expr::GetJsonField { expr, .. } => {
            refused_part(expr)
        }
        r::Expr::FunctionCall {
            function: Function::Builtin(builtin),
            args,
            ..
        } => {
            if !builtin.definition().column_default {
                return Some(refused_call(*builtin));
            }
            args.iter().find_map(refused_part)
        }
        r::Expr::SubqueryExpr(subquery) => (subquery.in_expr.as_deref().and_then(refused_part))
            .or_else(|| Some(NOT_A_CONSTANT_EXPRESSION.to_owned())),
        r::Expr::WithExpr(_) => Some(NOT_A_CONSTANT_EXPRESSION.to_owned()),
        _ => None,
    }
}

fn refused_call(builtin: BuiltinFunction) -> String {
    use BuiltinFunction as B;
    match builtin {
        B::Typeof => unsupported_function_call("IF"),
        B::ArrayFirst
        | B::ArrayLast
        | B::ArraySlice
        | B::ArrayIncludes
        | B::ArrayIncludesAll
        | B::ArrayIncludesAny
        | B::InternalLikeAll
        | B::InternalLikeAllArray
        | B::InternalLikeAny
        | B::InternalLikeAnyArray
        | B::InternalNotLikeAll
        | B::InternalNotLikeAllArray
        | B::InternalNotLikeAny
        | B::InternalNotLikeAnyArray => NOT_A_CONSTANT_EXPRESSION.to_owned(),
        _ => unsupported_function_call(&builtin.sql_name()),
    }
}
