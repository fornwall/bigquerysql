use crate::ast;
use crate::ast::visit::Node;

/// What the stored body of a CREATE statement names, as written.
#[derive(Debug)]
pub struct NamedObjects<'a> {
    /// The kind of object the statement creates, as BigQuery's error messages name it.
    pub object: &'static str,
    /// The name of the object the statement creates.
    pub target: &'a ast::PathExpression,
    /// The catalog tables the body reads; empty for a procedure.
    pub tables: Vec<&'a ast::PathExpression>,
    /// The functions and table-valued functions the body calls, builtins included.
    pub routines: Vec<&'a ast::PathExpression>,
}

/// `None` for a statement storing no body, a temporary function's or a templated function's, whose
/// body is not resolved at creation. A procedure's table reads are not held to its creation.
pub fn named_objects(stmt: &ast::Statement) -> Option<NamedObjects<'_>> {
    use ast::StatementKind as Kind;
    let (object, target, relation_arguments, reads_tables) = match &stmt.kind {
        Kind::CreateView(create) => {
            let object = match create.kind {
                ast::ViewKind::View => "view",
                ast::ViewKind::Materialized => "materialized view",
                ast::ViewKind::Approx => return None,
            };
            (object, &create.name, Vec::new(), true)
        }
        Kind::CreateFunction(create) => {
            if create.scope != ast::CreateScope::Default
                || is_templated(&create.declaration.parameters)
            {
                return None;
            }
            ("function", &create.declaration.name, Vec::new(), true)
        }
        Kind::CreateTableFunction(create) => {
            if is_templated(&create.declaration.parameters) {
                return None;
            }
            (
                "table function",
                &create.declaration.name,
                super::time_travel::relation_arguments(&create.declaration.parameters),
                true,
            )
        }
        Kind::CreateProcedure(create) => ("procedure", &create.name, Vec::new(), false),
        _ => return None,
    };
    let root = Node::Statement(stmt);
    let tables = if reads_tables {
        root.catalog_table_paths(&relation_arguments)
            .into_iter()
            .map(|table| table.path)
            .collect()
    } else {
        Vec::new()
    };
    let routines = root
        .descendants()
        .filter_map(|node| match node {
            Node::Expr(ast::Expr::FunctionCall { name, .. }) => Some(name),
            Node::Tvf(call) => Some(&call.name),
            _ => None,
        })
        .collect();
    Some(NamedObjects {
        object,
        target,
        tables,
        routines,
    })
}

fn is_templated(parameters: &ast::FunctionParameters) -> bool {
    parameters.parameters.iter().any(|parameter| {
        matches!(
            parameter.ty,
            ast::FunctionParameterType::Templated(ast::TemplatedParameterType {
                kind: ast::TemplatedTypeKind::AnyType,
                ..
            })
        )
    })
}
