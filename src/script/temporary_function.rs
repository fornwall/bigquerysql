use std::sync::Arc;

use crate::ast;
use crate::catalog::{
    ResolvedFunctionBody, SimpleFunction, TemplatedFunctionBody, UserDefinedFunction,
};
use crate::error::Result;
use crate::function::BuiltinFunction;
use crate::resolved::{CreateFunctionStmt, CreateMode, FunctionKind};

/// A function that a script has created with `CREATE TEMP FUNCTION`.
pub(super) struct TemporaryFunction {
    pub(super) definition: SimpleFunction,
    template: Option<(String, ast::Expr)>,
}

impl TemporaryFunction {
    pub(super) fn new(created: CreateFunctionStmt) -> Result<Self> {
        if created.create_mode != CreateMode::CreateDefault {
            reject!(
                "Clauses such as IF NOT EXISTS are not yet supported with CREATE TEMP FUNCTION"
            );
        }
        if let [name] = &created.name_path[..]
            && BuiltinFunction::lookup(&[name]).is_some()
        {
            reject!(
                "User-defined function name '{name}' conflicts with a reserved built-in function \
                 name"
            );
        }
        let is_sql = created.language == "SQL";
        let template = if is_sql && created.function_expression.is_none() {
            let template = crate::parse_expression(&created.code)?;
            Some((created.code, template))
        } else {
            None
        };
        let kind = if created.is_aggregate {
            FunctionKind::Aggregate
        } else {
            FunctionKind::Scalar
        };
        let definition = SimpleFunction {
            group: (!is_sql).then_some("js"),
            is_temporary: true,
            resolved_body: created
                .function_expression
                .map(|expr| ResolvedFunctionBody {
                    expr,
                    aggregate_expression_list: created.aggregate_expression_list,
                }),
            ..SimpleFunction::new(created.name_path, kind, created.signature)
        };
        Ok(TemporaryFunction {
            definition,
            template,
        })
    }
}

impl UserDefinedFunction for TemporaryFunction {
    fn definition(&self) -> &SimpleFunction {
        &self.definition
    }

    fn templated_body(&self) -> Option<TemplatedFunctionBody<'_>> {
        let (source, body) = self.template.as_ref()?;
        Some(TemplatedFunctionBody {
            source,
            body,
            default_project: None,
        })
    }

    fn specialize_sql_body(
        &self,
        specialized: SimpleFunction,
    ) -> Result<Arc<dyn UserDefinedFunction>> {
        Ok(Arc::new(specialized))
    }
}
