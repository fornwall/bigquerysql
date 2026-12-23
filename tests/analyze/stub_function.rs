use bigquerysql::catalog::{
    CatalogFunctionOptions, ResolvedFunctionBody, TemplatedFunctionBody, UserDefinedFunction,
};
use bigquerysql::resolved::{
    ComputedColumn, Expr, FunctionKind, FunctionSignature, FunctionSignatureArgument,
};
use bigquerysql::{ast, parse_expression};
use std::sync::{Arc, OnceLock};

use crate::schema::columns;

pub(crate) struct StubFunction {
    pub(crate) name_path: Vec<String>,
    pub(crate) kind: FunctionKind,
    pub(crate) signature: FunctionSignature,
    pub(crate) is_volatile: bool,
    pub(crate) options: Option<CatalogFunctionOptions>,
    pub(crate) group: Option<&'static str>,
    pub(crate) is_sql: bool,
    /// The body with the aggregate calls it reads.
    pub(crate) body: OnceLock<(Expr, Vec<ComputedColumn>)>,
    /// The body of a templated function in the project `p`, as SQL and parsed.
    pub(crate) template: Option<(String, ast::Expr)>,
}

/// The scalar function that `declaration` describes, as in `ds.f(x INT64) STRING`.
#[track_caller]
pub(crate) fn function(declaration: &str) -> StubFunction {
    let (name, rest) = declaration.split_once('(').expect("arguments");
    let (arguments, result_type) = rest.rsplit_once(") ").expect("a result type");
    let arguments = columns(arguments);
    let argument = |c: &bigquerysql::Column| FunctionSignatureArgument {
        name: c.name.to_string(),
        ty: Some(c.ty.clone()),
        is_not_aggregate: false,
    };
    StubFunction {
        name_path: name.split('.').map(str::to_string).collect(),
        kind: FunctionKind::Scalar,
        signature: FunctionSignature {
            arguments: arguments.iter().map(argument).collect(),
            result: Some(columns(&format!("r {result_type}"))[0].ty.clone()),
        },
        is_volatile: false,
        options: None,
        group: None,
        is_sql: false,
        body: OnceLock::new(),
        template: None,
    }
}

/// The function `f(x ANY TYPE)` in the project `p` with the body `sql`.
pub(crate) fn templated_function(sql: &str) -> StubFunction {
    let mut templated = function("f(x INT64) INT64");
    templated.signature.arguments[0].ty = None;
    templated.signature.result = None;
    templated.template = Some((sql.to_owned(), parse_expression(sql).unwrap()));
    templated
}

impl UserDefinedFunction for StubFunction {
    fn name_path(&self) -> &[String] {
        &self.name_path
    }

    fn kind(&self) -> FunctionKind {
        self.kind
    }

    fn signature(&self) -> &FunctionSignature {
        &self.signature
    }

    fn is_volatile(&self) -> bool {
        self.is_volatile
    }

    fn catalog_function_options(&self) -> Option<CatalogFunctionOptions> {
        self.options
    }

    fn group(&self) -> Option<&str> {
        self.group
    }

    fn is_sql_function(&self) -> bool {
        self.is_sql || self.body.get().is_some() || self.template.is_some()
    }

    fn templated_body(&self) -> Option<TemplatedFunctionBody<'_>> {
        let (source, expression) = self.template.as_ref()?;
        Some(TemplatedFunctionBody {
            source,
            expression,
            default_project: Some("p"),
        })
    }

    fn specialize_sql_body(
        &self,
        signature: FunctionSignature,
        body: Expr,
    ) -> bigquerysql::Result<Arc<dyn UserDefinedFunction>> {
        Ok(Arc::new(StubFunction {
            signature,
            body: (body, Vec::new()).into(),
            ..function("f(x INT64) INT64")
        }))
    }

    fn resolved_body(&self) -> Option<ResolvedFunctionBody<'_>> {
        let (expr, aggregate_expression_list) = self.body.get()?;
        Some(ResolvedFunctionBody {
            expr,
            aggregate_expression_list,
        })
    }
}
