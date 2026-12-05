use super::*;
use crate::types::{Collation, CollationName};
use crate::{BuiltinFunction, Function};

pub(super) fn unsupported_collation(spec: &str) -> String {
    format!("Collation '{spec}' is unsupported.")
}

pub(super) fn collation_name_of_a_schema_or_a_view_column(stmt: &r::Statement) -> Result<()> {
    schema_or_view_collation_outside_the_domain(stmt)
        .map_or(Ok(()), |spec| refuse(unsupported_collation(spec)))
}

pub(super) fn a_collation_the_service_refuses(
    nodes: &Nodes<'_>,
    checking: Checking,
    folded_script: bool,
) -> Result<()> {
    let mut written_spec: Option<&str> = None;
    let mut collated_refusal: Option<String> = None;
    for (node, called_body) in nodes.through_called_bodies() {
        let Some(expr) = node.as_expr() else {
            continue;
        };
        if let r::Expr::FunctionCall {
            function: Function::Builtin(BuiltinFunction::Collate),
            args,
            ..
        } = expr
            && !called_body
            && written_spec.is_none()
        {
            written_spec = spec_outside_the_domain(args);
        }
        if checking != Checking::FunctionBodyOnCall
            && collated_refusal.is_none()
            && let r::Expr::FunctionCall {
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
            collated_refusal =
                Some("Collation is not supported by ARRAY_IS_DISTINCT function.".to_owned());
        }
        if called_body {
            continue;
        }
        let (builtin, collation_list) = match expr {
            r::Expr::FunctionCall {
                function: Function::Builtin(builtin),
                collation_list,
                ..
            } => (*builtin, collation_list),
            r::Expr::AggregateFunctionCall(call) => match call.function {
                Function::Builtin(builtin) => (builtin, &call.collation_list),
                Function::UserDefined(_) => continue,
            },
            r::Expr::AnalyticFunctionCall(call) => match call.function {
                Function::Builtin(builtin) => (builtin, &call.collation_list),
                Function::UserDefined(_) => continue,
            },
            _ => continue,
        };
        if !(folded_script
            && matches!(
                builtin,
                BuiltinFunction::InternalIsDistinctFrom
                    | BuiltinFunction::InternalIsNotDistinctFrom
            ))
            && collated_refusal.is_none()
            && let Some(reported) = refused_with_a_collation(builtin)
        {
            collated_refusal = collation_list
                .operation()
                .filter(|collation| collation.is_specified())
                .map(|spec| {
                    let spec = collation_description(spec);
                    format!("Function '{reported}' with collation '{spec}' is not supported.")
                });
        }
    }
    if let Some(spec) = written_spec {
        return refuse(format!(
            "Collation '{spec}' in collate function is not supported."
        ));
    }
    collated_refusal.map_or(Ok(()), refuse)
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
            a_written_spec_reached_the_column(&output.column.collation, &written)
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

pub(super) fn a_written_spec_reached_the_column<'a>(
    collation: &'a Collation,
    written: &[&str],
) -> Option<&'a str> {
    match collation {
        Collation::Children(children) => children
            .iter()
            .rev()
            .find_map(|child| a_written_spec_reached_the_column(child, written)),
        scalar => scalar
            .outside_bigquerys_domain()
            .filter(|spec| written.contains(spec)),
    }
}
