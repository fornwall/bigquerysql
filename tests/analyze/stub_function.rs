use bigquerysql::catalog::{SimpleFunction, TemplatedFunctionBody, UserDefinedFunction};
use bigquerysql::resolved::{FunctionKind, FunctionSignature, FunctionSignatureArgument};
use bigquerysql::{ast, parse_expression};
use std::sync::Arc;

use crate::schema::columns;

/// The scalar function that `declaration` describes, as in `ds.f(x INT64) STRING`.
#[track_caller]
pub(crate) fn function(declaration: &str) -> SimpleFunction {
    let (name, rest) = declaration.split_once('(').expect("arguments");
    let (arguments, result_type) = rest.rsplit_once(") ").expect("a result type");
    let arguments = columns(arguments);
    let argument = |c: &bigquerysql::Column| FunctionSignatureArgument {
        name: c.name.to_string(),
        ty: Some(c.ty.clone()),
        is_not_aggregate: false,
    };
    let signature = FunctionSignature {
        arguments: arguments.iter().map(argument).collect(),
        result: Some(columns(&format!("r {result_type}"))[0].ty.clone()),
    };
    SimpleFunction::new(name.split('.'), FunctionKind::Scalar, signature)
}

/// A function in the project `p` with an `ANY TYPE` argument.
pub(crate) struct TemplatedFunction {
    definition: SimpleFunction,
    sql: String,
    body: ast::Expr,
}

/// The function `name(x ANY TYPE)` in the project `p` with the body `sql`.
pub(crate) fn templated_function(name: &str, sql: &str) -> TemplatedFunction {
    let mut definition = function(&format!("{name}(x INT64) INT64"));
    definition.signature.arguments[0].ty = None;
    definition.signature.result = None;
    TemplatedFunction {
        definition,
        sql: sql.to_owned(),
        body: parse_expression(sql).unwrap(),
    }
}

impl UserDefinedFunction for TemplatedFunction {
    fn definition(&self) -> &SimpleFunction {
        &self.definition
    }

    fn templated_body(&self) -> Option<TemplatedFunctionBody<'_>> {
        Some(TemplatedFunctionBody {
            source: &self.sql,
            body: &self.body,
            default_project: Some("p"),
        })
    }

    fn specialize_sql_body(
        &self,
        specialized: SimpleFunction,
    ) -> bigquerysql::Result<Arc<dyn UserDefinedFunction>> {
        Ok(Arc::new(specialized))
    }
}
