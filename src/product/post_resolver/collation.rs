use super::*;
use crate::function::{BuiltinFunction, Function};
use crate::types::{Collation, CollationName};

pub(super) fn unsupported_collation(spec: &str) -> String {
    format!("Collation '{spec}' is unsupported.")
}

pub(super) fn collation_name_of_a_schema_or_a_view_column(stmt: &r::Statement) -> Result<()> {
    schema_or_view_collation_outside_the_domain(stmt)
        .map_or(Ok(()), |spec| refuse(unsupported_collation(spec)))
}

/// The collation refusals of a call BigQuery checks before reading its arguments: a COLLATE
/// call's spec, then a function it refuses to call with a collation.
pub(super) fn before_arguments(expr: &r::Expr, folded_script: bool) -> Result<()> {
    if let r::Expr::FunctionCall {
        function: Function::Builtin(BuiltinFunction::Collate),
        args,
        ..
    } = expr
        && let Some(spec) = spec_outside_the_domain(args)
    {
        return refuse(format!(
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
    let Some(reported) = refused_with_a_collation(builtin) else {
        return Ok(());
    };
    match collation_list
        .operation()
        .filter(|collation| collation.is_specified())
    {
        Some(spec) => refuse(format!(
            "Function '{reported}' with collation '{}' is not supported.",
            collation_description(spec)
        )),
        None => Ok(()),
    }
}

/// ARRAY_IS_DISTINCT of collated strings, which BigQuery refuses once it has read the argument.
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
        return refuse("Collation is not supported by ARRAY_IS_DISTINCT function.");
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

fn refused_with_a_collation(builtin: BuiltinFunction) -> Option<&'static str> {
    match builtin {
        BuiltinFunction::InternalIsDistinctFrom | BuiltinFunction::InternalIsNotDistinctFrom => {
            Some(builtin.name())
        }
        BuiltinFunction::ApproxCountDistinct | BuiltinFunction::RangeBucket => Some(builtin.name()),
        BuiltinFunction::HllCountInit => Some("init"),
        _ => None,
    }
}

fn spec_outside_the_domain(args: &[r::Expr]) -> Option<&str> {
    match args.get(1) {
        Some(r::Expr::Literal {
            value: r::Value::String(spec),
            ..
        }) => CollationName::written(spec)
            .outside_bigquerys_domain()
            .map(|_| spec.as_str()),
        _ => unreachable!("COLLATE's pre-resolution constraint requires a string literal"),
    }
}

pub(super) fn specs_written_by_a_collate_call(stmt: &r::Statement) -> Vec<&str> {
    r::visit::Node::Statement(stmt)
        .descendants()
        .filter_map(|node| match node.as_expr() {
            Some(r::Expr::FunctionCall {
                function: Function::Builtin(BuiltinFunction::Collate),
                args,
                ..
            }) => spec_outside_the_domain(args),
            _ => None,
        })
        .collect()
}

fn schema_or_view_collation_outside_the_domain(stmt: &r::Statement) -> Option<&str> {
    if let Some(view) = view_base(stmt) {
        let written = specs_written_by_a_collate_call(stmt);
        return view.output_column_list.iter().rev().find_map(|output| {
            written_spec_reaching_the_column(&output.column.collation, &written)
        });
    }
    match stmt {
        r::Statement::CreateSchema(schema) => schema.collation_name.outside_bigquerys_domain(),
        r::Statement::AlterObject(alter) if alter.object == r::AlterObject::Schema => alter
            .alter_action_list
            .iter()
            .find_map(|action| match action {
                r::AlterAction::SetCollate { collation_name } => {
                    collation_name.outside_bigquerys_domain()
                }
                _ => None,
            }),
        _ => None,
    }
}

pub(super) fn written_spec_reaching_the_column<'a>(
    collation: &'a Collation,
    written: &[&str],
) -> Option<&'a str> {
    match collation {
        Collation::Children(children) => children
            .iter()
            .rev()
            .find_map(|child| written_spec_reaching_the_column(child, written)),
        scalar => scalar
            .outside_bigquerys_domain()
            .filter(|spec| written.contains(spec)),
    }
}
