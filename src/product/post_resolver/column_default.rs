use super::*;
use crate::function::{BuiltinFunction, Function};

pub(super) fn declared_column_default(column: &r::ColumnDefinition) -> Result<()> {
    let Some(default) = &column.default_value else {
        return Ok(());
    };
    unsupported_call(&column.name, default)?;
    let (Some(annotations), r::Expr::Literal { value, .. }) =
        (&column.annotations, &default.expression)
    else {
        return Ok(());
    };
    match first_overlong_value(&column.name, &column.ty, annotations, value) {
        Some(message) => Err(Error::invalid_column_default(None, message)),
        None => Ok(()),
    }
}

fn first_overlong_value(
    path: &str,
    ty: &Type,
    annotations: &r::ColumnAnnotations,
    value: &r::Value,
) -> Option<String> {
    match (ty, value) {
        (Type::String, r::Value::String(text)) => overlong(
            path,
            "STRING",
            annotations.type_parameters,
            text.chars().count(),
        ),
        (Type::Bytes, r::Value::Bytes(bytes)) => {
            overlong(path, "BYTES", annotations.type_parameters, bytes.len())
        }
        (Type::Struct(fields), r::Value::Struct(values)) => fields
            .iter()
            .zip(values)
            .zip(&annotations.child_list)
            .find_map(|((field, value), child)| {
                let name = field.name.as_deref().unwrap_or_default();
                first_overlong_value(&format!("{path}.{name}"), &field.ty, child, value)
            }),
        (Type::Array(element), r::Value::Array(values)) => {
            let child = annotations.child_list.first()?;
            values
                .iter()
                .find_map(|value| first_overlong_value(path, element, child, value))
        }
        _ => None,
    }
}

fn overlong(
    path: &str,
    type_name: &str,
    parameters: TypeParameters,
    length: usize,
) -> Option<String> {
    let TypeParameters::StringLength(ParameterBound::Written(max)) = parameters else {
        return None;
    };
    i64::try_from(length)
        .is_ok_and(|length| length > max)
        .then(|| {
            let violation =
                crate::service::message::value_over_maximum_length(type_name, max, length);
            format!("Field {path}: {violation}")
        })
}

pub(super) fn first_altered_column_default(stmt: &r::Statement) -> Result<()> {
    let r::Statement::AlterObject(alter) = stmt else {
        return Ok(());
    };
    for action in &alter.alter_action_list {
        match action {
            r::AlterAction::AlterColumnSetDefault(set) => {
                unsupported_call(&set.column, &set.default_value)?;
            }
            r::AlterAction::AddColumn(_)
            | r::AlterAction::SetOptions { .. }
            | r::AlterAction::AddConstraint(_)
            | r::AlterAction::DropConstraint { .. }
            | r::AlterAction::DropPrimaryKey { .. }
            | r::AlterAction::DropColumn { .. }
            | r::AlterAction::RenameColumn { .. }
            | r::AlterAction::RenameTo { .. }
            | r::AlterAction::SetCollate { .. }
            | r::AlterAction::AlterColumnOptions { .. }
            | r::AlterAction::AlterColumnDropNotNull { .. }
            | r::AlterAction::AlterColumnDropGenerated { .. }
            | r::AlterAction::AlterColumnDropDefault { .. }
            | r::AlterAction::AlterColumnSetDataType(_)
            | r::AlterAction::Rebuild => {}
        }
    }
    Ok(())
}

pub(super) fn added_column_default(column: &r::ColumnDefinition) -> Option<String> {
    let default = column.default_value.as_ref()?;
    let (field, sql) = (&column.name, &default.sql);
    Some(format!(
        "Add field with default value to an existing table schema is not supported; Field: \
         {field}. You can achieve the same result by executing the following 3 statements: \n1. \
         ALTER TABLE my_table ADD COLUMN {field}; \n2. ALTER TABLE my_table ALTER COLUMN {field} \
         SET DEFAULT {sql}; \n3. UPDATE my_table SET {field} = {sql} WHERE TRUE; \n"
    ))
}

fn user_defined_call(default: &r::ColumnDefaultValue) -> Option<String> {
    use crate::ast::visit::{Node, Visitable as _};
    r::visit::Node::Expr(&default.expression)
        .descendants()
        .any(|node| {
            matches!(
                node,
                r::visit::Node::Expr(r::Expr::FunctionCall {
                    function: Function::UserDefined(_),
                    ..
                })
            )
        })
        .then_some(())?;
    let written = crate::parser::parse_expression(&default.sql).ok()?;
    written.as_node().descendants().find_map(|node| match node {
        Node::Expr(crate::ast::Expr::FunctionCall { name, .. }) => {
            let names: Vec<_> = name
                .names
                .iter()
                .map(crate::ast::Identifier::as_str)
                .collect();
            let called = match names.as_slice() {
                [safe, called @ ..] if safe.eq_ignore_ascii_case("SAFE") && !called.is_empty() => {
                    called
                }
                names => names,
            };
            let builtin = match called {
                [single] => BuiltinFunction::lookup_by_name_or_alias(single),
                names => BuiltinFunction::lookup(names),
            };
            builtin
                .is_none()
                .then(|| name.span.text(&default.sql).to_owned())
        }
        _ => None,
    })
}

fn unsupported_call(column: &str, default: &r::ColumnDefaultValue) -> Result<()> {
    if let Some(name) = user_defined_call(default) {
        return Err(Error::invalid_column_default(
            None,
            format!(
                "Invalid default value expression for column {column}; Function not found: {name}"
            ),
        ));
    }
    let reason = match check_default(&default.expression) {
        DefaultCheck::UnsupportedCall(name) => {
            crate::product::option_setting::unsupported_function_call(&name)
        }
        DefaultCheck::NotConstant => {
            crate::product::option_setting::NOT_A_CONSTANT_EXPRESSION.to_string()
        }
        DefaultCheck::Constant | DefaultCheck::Unchecked => return Ok(()),
    };
    Err(Error::invalid_column_default(
        None,
        format!("Invalid default value expression for column {column}; {reason}"),
    ))
}

/// What the column default rule finds in a default value expression.
enum DefaultCheck {
    /// Literals, and casts, structs, field accesses and allowed calls over them.
    Constant,
    /// A call to a function a default value may not call, named as the message names it.
    UnsupportedCall(String),
    /// A call rejected as not a constant expression, without naming the function.
    NotConstant,
    /// An expression this rule leaves to other checks.
    Unchecked,
}

fn check_default(expr: &r::Expr) -> DefaultCheck {
    match expr {
        r::Expr::Literal { .. } => DefaultCheck::Constant,
        r::Expr::Cast { expr, format, .. } => {
            let format = format
                .as_deref()
                .into_iter()
                .flat_map(|cast| std::iter::once(&cast.format).chain(cast.time_zone.iter()));
            check_each(std::iter::once(expr.as_ref()).chain(format))
        }
        r::Expr::MakeStruct { fields, .. } => check_each(fields.iter()),
        r::Expr::GetStructField { expr, .. } | r::Expr::GetJsonField { expr, .. } => {
            check_default(expr)
        }
        r::Expr::FunctionCall { function, args, .. } => match function {
            Function::Builtin(builtin) if builtin.allowed_in_column_default() => {
                check_each(args.iter())
            }
            Function::Builtin(builtin) => check_disallowed_builtin(*builtin),
            Function::UserDefined(_) => DefaultCheck::Unchecked,
        },
        r::Expr::ColumnRef { .. }
        | r::Expr::CatalogColumnRef { .. }
        | r::Expr::ArgumentRef { .. }
        | r::Expr::AggregateFunctionCall(_)
        | r::Expr::ArrayAggregate(_)
        | r::Expr::AnalyticFunctionCall(_)
        | r::Expr::Parameter { .. }
        | r::Expr::Constant { .. }
        | r::Expr::SystemVariable { .. }
        | r::Expr::MakeProto { .. }
        | r::Expr::SubqueryExpr(_)
        | r::Expr::GetProtoField { .. }
        | r::Expr::WithExpr(_)
        | r::Expr::GraphGetElementProperty(_) => DefaultCheck::Unchecked,
    }
}

fn check_each<'a>(exprs: impl Iterator<Item = &'a r::Expr>) -> DefaultCheck {
    let mut result = DefaultCheck::Constant;
    for expr in exprs {
        let checked = check_default(expr);
        match checked {
            DefaultCheck::Unchecked => return DefaultCheck::Unchecked,
            DefaultCheck::UnsupportedCall(_) | DefaultCheck::NotConstant => {
                if matches!(result, DefaultCheck::Constant) {
                    result = checked;
                }
            }
            DefaultCheck::Constant => {}
        }
    }
    result
}

fn check_disallowed_builtin(builtin: BuiltinFunction) -> DefaultCheck {
    use BuiltinFunction::*;
    match builtin {
        Typeof => DefaultCheck::UnsupportedCall("IF".to_string()),
        ArrayFirst
        | ArrayLast
        | ArraySlice
        | ArrayIncludes
        | ArrayIncludesAll
        | ArrayIncludesAny
        | InternalLikeAll
        | InternalLikeAllArray
        | InternalLikeAny
        | InternalLikeAnyArray
        | InternalNotLikeAll
        | InternalNotLikeAllArray
        | InternalNotLikeAny
        | InternalNotLikeAnyArray => DefaultCheck::NotConstant,
        _ => DefaultCheck::UnsupportedCall(builtin.sql_name()),
    }
}
