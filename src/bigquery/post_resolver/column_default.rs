use super::*;
use crate::bigquery::option_setting::{NOT_A_CONSTANT_EXPRESSION, unsupported_function_call};
use crate::bigquery::table_schema::value_over_maximum_length;
use crate::function::{BuiltinFunction, Function};

pub(super) fn declared_column_default(column: &r::ColumnDefinition) -> Result<()> {
    let Some(default) = &column.default_value else {
        return Ok(());
    };
    unsupported_call(&column.name, default)?;
    let (Some(field), r::Expr::Literal { value, .. }) =
        (DeclaredField::of(column), &default.expression)
    else {
        return Ok(());
    };
    reject_value_if(first_overlong_value(&field, value))
}

fn first_overlong_value(field: &DeclaredField<'_>, value: &r::Value) -> Option<String> {
    let (type_name, length) = match value {
        r::Value::String(text) => ("STRING", text.chars().count()),
        r::Value::Bytes(bytes) => ("BYTES", bytes.len()),
        r::Value::Struct(values) => {
            let mut fields = field.children().zip(values);
            return fields.find_map(|(field, value)| first_overlong_value(&field, value));
        }
        r::Value::Array(values) => {
            let element = field.children().next()?;
            return (values.iter()).find_map(|value| first_overlong_value(&element, value));
        }
        _ => return None,
    };
    let TypeParameters::StringLength(max) = field.annotations.type_parameters else {
        return None;
    };
    i64::try_from(length)
        .is_ok_and(|length| length > max)
        .then(|| {
            let violation = value_over_maximum_length(type_name, max, length);
            format!("Field {}: {violation}", field.path)
        })
}

pub(super) fn altered_column_defaults(alter: &r::AlterObjectStmt) -> Result<()> {
    for action in &alter.alter_action_list {
        if let r::AlterAction::AlterColumnSetDefault(set) = action {
            unsupported_call(&set.column, &set.default_value)?;
        }
    }
    Ok(())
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

fn user_defined_call(default: &r::ColumnDefaultValue) -> Option<String> {
    use crate::ast::visit::{Node, Visitable as _};
    if !calls_a_user_defined_function(&default.expression) {
        return None;
    }
    let written = crate::parser::parse_expression(&default.sql).ok()?;
    written.as_node().descendants().find_map(|node| match node {
        Node::Expr(crate::ast::Expr::FunctionCall { name, .. }) => {
            let names = name.name_strs();
            let called = match names.as_slice() {
                [safe, called @ ..] if safe.eq_ignore_case("SAFE") && !called.is_empty() => called,
                names => names,
            };
            BuiltinFunction::lookup(called)
                .is_none()
                .then(|| name.span.text(&default.sql).to_owned())
        }
        _ => None,
    })
}

fn unsupported_call(column: &str, default: &r::ColumnDefaultValue) -> Result<()> {
    if let Some(name) = user_defined_call(default) {
        return reject_value(format!(
            "Invalid default value expression for column {column}; Function not found: {name}"
        ));
    }
    let mut reason = None;
    if !decides_default(&default.expression, &mut reason) {
        return Ok(());
    }
    reject_value_if(
        reason.map(|reason| {
            format!("Invalid default value expression for column {column}; {reason}")
        }),
    )
}

/// Whether `expr` consists of literals, and of casts, structs, field accesses and builtin calls
/// over them. Notes in `reason` why the first call that a default value may not have is refused.
/// Other checks decide about any other expression.
fn decides_default(expr: &r::Expr, reason: &mut Option<String>) -> bool {
    let mut decides = |expr| decides_default(expr, reason);
    match expr {
        r::Expr::Literal { .. } => true,
        r::Expr::Cast { expr, format, .. } => {
            decides(expr)
                && format.as_deref().is_none_or(|cast| {
                    decides(&cast.format) && cast.time_zone.as_ref().is_none_or(decides)
                })
        }
        r::Expr::MakeStruct { fields, .. } => fields.iter().all(decides),
        r::Expr::GetStructField { expr, .. } | r::Expr::GetJsonField { expr, .. } => decides(expr),
        r::Expr::FunctionCall {
            function: Function::Builtin(builtin),
            args,
            ..
        } => {
            if builtin.definition().column_default {
                return args.iter().all(decides);
            }
            reason.get_or_insert_with(|| refused_call(*builtin));
            true
        }
        _ => false,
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
