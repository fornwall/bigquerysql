use super::*;
use crate::function::{BuiltinFunction, Function};
use crate::types::{Collation, CollationName};

pub(super) fn unsupported_collation(spec: &str) -> String {
    format!("Collation '{spec}' is unsupported.")
}

pub(super) fn collation_name_of_a_schema_or_a_view_column(stmt: &r::Statement) -> Result<()> {
    unsupported_schema_or_view_collation(stmt)
        .map_or(Ok(()), |spec| reject(unsupported_collation(spec)))
}

/// The collation rejections of a call BigQuery checks before reading its arguments: a COLLATE
/// call's spec, then a function BigQuery does not call with a collation.
pub(super) fn before_arguments(expr: &r::Expr, folded_script: bool) -> Result<()> {
    if let r::Expr::FunctionCall {
        function: Function::Builtin(BuiltinFunction::Collate),
        args,
        ..
    } = expr
        && let Some(spec) = unsupported_collate_spec(args)
    {
        return reject(format!(
            "Collation '{spec}' in collate function is not supported."
        ));
    }
    let (builtin, collation_list) = match expr {
        r::Expr::FunctionCall {
            function: Function::Builtin(builtin),
            collation_list,
            ..
        } => (*builtin, collation_list),
        r::Expr::AggregateFunctionCall(call) => match call.function {
            Function::Builtin(builtin) => (builtin, &call.collation_list),
            Function::UserDefined(_) => return Ok(()),
        },
        r::Expr::AnalyticFunctionCall(call) => match call.function {
            Function::Builtin(builtin) => (builtin, &call.collation_list),
            Function::UserDefined(_) => return Ok(()),
        },
        _ => return Ok(()),
    };
    if folded_script
        && matches!(
            builtin,
            BuiltinFunction::InternalIsDistinctFrom | BuiltinFunction::InternalIsNotDistinctFrom
        )
    {
        return Ok(());
    }
    let Some(reported) = name_if_collation_is_unsupported(builtin) else {
        return Ok(());
    };
    match collation_list
        .operation()
        .filter(|collation| collation.is_specified())
    {
        Some(spec) => reject(format!(
            "Function '{reported}' with collation '{}' is not supported.",
            collation_description(spec)
        )),
        None => Ok(()),
    }
}

/// ARRAY_IS_DISTINCT of collated strings, which BigQuery rejects once it has read the argument.
pub(super) fn collated_array_is_distinct(expr: &r::Expr) -> Result<()> {
    if let r::Expr::FunctionCall {
        function: Function::Builtin(BuiltinFunction::ArrayIsDistinct),
        args,
        error_mode: r::ErrorMode::DefaultErrorMode,
        ..
    } = expr
        && args.first().is_some_and(|arg| {
            matches!(arg.ty(), Type::Array(element) if **element == Type::String)
                && arg.value_collation().is_specified()
        })
    {
        return reject("Collation is not supported by ARRAY_IS_DISTINCT function.");
    }
    Ok(())
}

fn collation_description(collation: &Collation) -> String {
    match collation {
        Collation::Unspecified => "_".to_owned(),
        Collation::Named(name) => name.to_string(),
        Collation::UndCi => "und:ci".to_owned(),
        Collation::Children(children) => format!(
            "[{}]",
            children
                .iter()
                .map(collation_description)
                .collect::<Vec<_>>()
                .join(","),
        ),
    }
}

fn name_if_collation_is_unsupported(builtin: BuiltinFunction) -> Option<&'static str> {
    match builtin {
        BuiltinFunction::InternalIsDistinctFrom
        | BuiltinFunction::InternalIsNotDistinctFrom
        | BuiltinFunction::ApproxCountDistinct
        | BuiltinFunction::RangeBucket => Some(builtin.name()),
        BuiltinFunction::HllCountInit => Some("init"),
        _ => None,
    }
}

fn unsupported_collate_spec(args: &[r::Expr]) -> Option<&str> {
    match args.get(1) {
        Some(r::Expr::Literal {
            value: r::Value::String(spec),
            ..
        }) => CollationName::written(spec)
            .unsupported_name()
            .map(|_| spec.as_str()),
        _ => unreachable!("COLLATE's pre-resolution constraint requires a string literal"),
    }
}

pub(super) fn unsupported_collate_specs(stmt: &r::Statement) -> Vec<&str> {
    r::visit::Node::Statement(stmt)
        .descendants()
        .filter_map(|node| match node.as_expr() {
            Some(r::Expr::FunctionCall {
                function: Function::Builtin(BuiltinFunction::Collate),
                args,
                ..
            }) => unsupported_collate_spec(args),
            _ => None,
        })
        .collect()
}

fn unsupported_schema_or_view_collation(stmt: &r::Statement) -> Option<&str> {
    if let Some(view) = view_base(stmt) {
        let written = unsupported_collate_specs(stmt);
        return view
            .output_column_list
            .iter()
            .rev()
            .find_map(|output| unsupported_spec_of_column(&output.column.collation, &written));
    }
    match stmt {
        r::Statement::CreateSchema(schema) => schema.collation_name.unsupported_name(),
        r::Statement::AlterObject(alter) if alter.object == r::AlterObject::Schema => alter
            .alter_action_list
            .iter()
            .find_map(|action| match action {
                r::AlterAction::SetCollate { collation_name } => collation_name.unsupported_name(),
                _ => None,
            }),
        _ => None,
    }
}

pub(super) fn unsupported_spec_of_column<'a>(
    collation: &'a Collation,
    written: &[&str],
) -> Option<&'a str> {
    match collation {
        Collation::Children(children) => children
            .iter()
            .rev()
            .find_map(|child| unsupported_spec_of_column(child, written)),
        scalar => scalar
            .unsupported_name()
            .filter(|spec| written.contains(spec)),
    }
}
