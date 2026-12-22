use bigquerysql::catalog::{
    CatalogFunctionOptions, FunctionNameInErrors, ResolvedFunctionBody, UserDefinedArgument,
    UserDefinedFunction, UserDefinedFunctionSignature,
};
use bigquerysql::resolved::{Expr, FunctionKind};

use crate::schema::columns;

#[derive(Debug)]
pub(crate) struct StubFunction {
    pub(crate) name_path: Vec<String>,
    pub(crate) kind: FunctionKind,
    pub(crate) signature: UserDefinedFunctionSignature,
    pub(crate) is_volatile: bool,
    pub(crate) options: Option<CatalogFunctionOptions>,
    pub(crate) name_in_errors: Option<FunctionNameInErrors<'static>>,
    pub(crate) is_sql: bool,
    pub(crate) body: Option<Expr>,
    pub(crate) sql_parameter_name: Option<&'static str>,
}

/// The scalar function that `declaration` describes, as in `ds.f(x INT64) STRING`.
#[track_caller]
pub(crate) fn function(declaration: &str) -> StubFunction {
    let (name, rest) = declaration.split_once('(').expect("arguments");
    let (arguments, result_type) = rest.rsplit_once(") ").expect("a result type");
    let arguments = columns(arguments);
    let argument = |c: &bigquerysql::Column| UserDefinedArgument::new(c.name(), c.ty().clone());
    StubFunction {
        name_path: name.split('.').map(str::to_string).collect(),
        kind: FunctionKind::Scalar,
        signature: UserDefinedFunctionSignature {
            arguments: arguments.iter().map(argument).collect(),
            result_type: columns(&format!("r {result_type}"))[0].ty().clone(),
        },
        is_volatile: false,
        options: None,
        name_in_errors: None,
        is_sql: false,
        body: None,
        sql_parameter_name: None,
    }
}

impl UserDefinedFunction for StubFunction {
    fn name_path(&self) -> &[String] {
        &self.name_path
    }

    fn kind(&self) -> FunctionKind {
        self.kind
    }

    fn signature(&self) -> &UserDefinedFunctionSignature {
        &self.signature
    }

    fn is_volatile(&self) -> bool {
        self.is_volatile
    }

    fn catalog_function_options(&self) -> Option<CatalogFunctionOptions> {
        self.options
    }

    fn name_in_errors(&self) -> Option<FunctionNameInErrors<'_>> {
        self.name_in_errors
    }

    fn is_sql_function(&self) -> bool {
        self.is_sql || self.body.is_some()
    }

    fn resolved_body(&self) -> Option<ResolvedFunctionBody<'_>> {
        self.body.as_ref().map(|expr| ResolvedFunctionBody {
            expr,
            aggregate_expression_list: &[],
        })
    }

    fn sql_parameter_name(&self, _index: usize) -> Option<&str> {
        self.sql_parameter_name
    }
}
