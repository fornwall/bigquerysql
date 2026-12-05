use super::*;

pub(super) fn variable_in_a_stored_body(stmt: &r::Statement) -> Result<()> {
    let Some(body) = stored_body(stmt) else {
        return Ok(());
    };
    let nodes = std::iter::once(body.node)
        .chain(body.aggregates.iter().map(r::visit::Node::ComputedColumn));
    for node in nodes.flat_map(r::visit::Node::descendants) {
        let (variable, is_script_variable) = match node.as_expr() {
            Some(r::Expr::SystemVariable { name_path, .. }) => {
                (format!("system variable @@{}", name_path.join(".")), false)
            }
            Some(r::Expr::Constant { constant, .. }) if constant.is_script_variable() => (
                format!(
                    "script variable {}",
                    constant.name_path().last().map_or("", String::as_str)
                ),
                true,
            ),
            _ => continue,
        };
        let message = format!(
            "Invalid reference to {variable}{}",
            body.in_function
                .map_or_default(|name| format!("; in function {name}"))
        );
        return if is_script_variable {
            Err(Error::script_step_restriction(None, message))
        } else {
            refuse(message)
        };
    }
    Ok(())
}

struct StoredBody<'a> {
    node: r::visit::Node<'a>,
    aggregates: &'a [r::ComputedColumn],
    in_function: Option<&'a str>,
}

fn stored_body(stmt: &r::Statement) -> Option<StoredBody<'_>> {
    match stmt {
        r::Statement::CreateView(view) => Some(StoredBody {
            node: r::visit::Node::Scan(view.base.query.as_ref()?),
            aggregates: &[],
            in_function: None,
        }),
        r::Statement::CreateTableFunction(function) => Some(StoredBody {
            node: r::visit::Node::Scan(function.query.as_ref()?),
            aggregates: &[],
            in_function: None,
        }),
        r::Statement::CreateFunction(function) => Some(StoredBody {
            node: r::visit::Node::Expr(function.function_expression.as_ref()?),
            aggregates: &function.aggregate_expression_list,
            in_function: match function.create_scope {
                r::CreateScope::CreateTemp => function.name_path.last().map(String::as_str),
                _ => None,
            },
        }),
        _ => None,
    }
}
