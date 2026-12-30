use super::*;

/// Refuses a variable in a stored body, and a system variable in any function.
pub(super) fn stored_body_variable(stmt: &r::Statement) -> Result<()> {
    let place = match stmt {
        S::CreateView(_) | S::CreateTableFunction(_) => String::new(),
        S::CreateFunction(function) if function.is_temp => {
            (function.name_path.last()).map_or_default(|name| format!("; in function {name}"))
        }
        S::CreateFunction(_) => String::new(),
        _ => return Ok(()),
    };
    for node in nodes_except_options(Node::Statement(stmt)) {
        match node.as_expr() {
            Some(r::Expr::SystemVariable { name, .. }) => {
                reject!("Invalid reference to system variable @@{name}{place}")
            }
            Some(r::Expr::Constant { constant }) => {
                let name = &constant.name;
                return Err(Error::analysis(
                    AnalysisKind::ScriptStepRestriction,
                    format!("Invalid reference to script variable {name}{place}"),
                ));
            }
            _ => {}
        }
    }
    Ok(())
}
