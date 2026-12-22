use std::sync::Arc;

use super::ddl::function::FunctionArgument;
use super::expr::call::{UnresolvedCall, user_defined_call};
use super::{Analyzer, functions};
use crate::catalog::TableValuedFunctionArgumentKind;
use crate::error::{AnalysisKind, Error, Result, Span};
use crate::function::UserDefinedFunction;
use crate::resolved as r;
use crate::{ascii, ast};

/// The SQL function templates an analyzer resolves through.
#[derive(Default)]
pub(super) struct TemplatedFunctions<'a> {
    /// Name paths of the templates whose bodies are being resolved, outermost first.
    resolving: Vec<Vec<String>>,
    /// The default project of the template body this analyzer resolves.
    pub(super) default_project: Option<&'a str>,
    /// Each template called so far with the function it specializes to for the argument types.
    specializations: Vec<[Arc<dyn UserDefinedFunction>; 2]>,
}

impl Analyzer<'_> {
    /// Matches a call of the SQL template `function`, whose arguments are resolved as `args`.
    pub(super) fn resolve_templated_function_call(
        &mut self,
        function: &Arc<dyn UserDefinedFunction>,
        call: &UnresolvedCall<'_>,
        args: Vec<r::Expr>,
    ) -> Result<functions::ResolvedCall> {
        let args = self.bind_user_defined_arguments(&**function, call, args)?;
        let name = &call.name;
        let resolving = &self.templated_functions.resolving;
        if (resolving.iter()).any(|path| ascii::same_names(path, function.name_path())) {
            return Err(Error::invalid_clause(
                Some(call.span),
                format!(
                    "The function Templated_SQL_Function:{name} is recursive\nInvalid function {name}"
                ),
            ));
        }
        let mut arguments = function.signature().arguments.clone();
        for (argument, arg) in arguments.iter_mut().zip(&args) {
            argument.ty = Some(arg.ty().clone());
        }
        let specializations = &self.templated_functions.specializations;
        let known = specializations.iter().find(|[template, specialized]| {
            Arc::ptr_eq(template, function) && specialized.signature().arguments == arguments
        });
        let specialized = match known {
            Some([_, specialized]) => Arc::clone(specialized),
            None => {
                let specialized =
                    self.specialize_template(&**function, name, call.span, arguments, &args)?;
                let specializations = &mut self.templated_functions.specializations;
                specializations.push([Arc::clone(function), Arc::clone(&specialized)]);
                specialized
            }
        };
        user_defined_call(specialized, args)
    }

    fn specialize_template(
        &mut self,
        function: &dyn UserDefinedFunction,
        name: &str,
        span: Span,
        arguments: Vec<r::FunctionSignatureArgument>,
        args: &[r::Expr],
    ) -> Result<Arc<dyn UserDefinedFunction>> {
        let template = function
            .templated_body()
            .expect("the caller selected a SQL template");
        let mut analyzer = Analyzer::new(
            self.catalog,
            template.source,
            crate::ast::visit::Node::Expr(template.expression),
            self.analyze_options,
        );
        analyzer.defers_body = true;
        analyzer.templated_functions.default_project = template.default_project;
        if template.default_project.is_none() {
            let callers = &mut analyzer.prefetch.callers;
            callers.clone_from(&self.prefetch.callers);
            callers.extend(self.prefetch.root);
        }
        analyzer.prefetch.root = Some(crate::ast::visit::Node::Expr(template.expression));
        analyzer.recursion = self.recursion.clone();
        analyzer.next_column_id = self.next_column_id;
        let resolving = &mut analyzer.templated_functions.resolving;
        resolving.clone_from(&self.templated_functions.resolving);
        resolving.push(function.name_path().to_vec());
        let body_arguments: Vec<_> = (arguments.iter().zip(args))
            .map(|(argument, arg)| FunctionArgument {
                name: argument.name.clone(),
                kind: TableValuedFunctionArgumentKind::Scalar(arg.ty().clone()),
                mode: ast::ProcedureParameterMode::In,
                argument_kind: r::ArgumentKind::Scalar,
            })
            .collect();
        let body = analyzer
            .resolve_function_body_expression(&body_arguments, template.expression)
            .map_err(|error| {
                if error.is_unsupported()
                    || matches!(
                        error.analysis_kind(),
                        Some(AnalysisKind::TableNotFound | AnalysisKind::CatalogFailure)
                    ) && error.object_path().is_some()
                {
                    return error;
                }
                Error::invalid_clause(
                    Some(span),
                    format!(
                        "Invalid function {name}\n{}\nAnalysis of function \
                         Templated_SQL_Function:{name} failed",
                        nested_function_failure(error.message())
                    ),
                )
            })?;
        for node in r::visit::Node::Expr(&body).descendants() {
            match node {
                r::visit::Node::Expr(r::Expr::Constant { constant, .. })
                    if constant.is_script_variable() =>
                {
                    return Err(Error::bigquery_restriction(
                        None,
                        format!(
                            "Invalid reference to script variable {}; in templated function {name}",
                            constant.name_path().last().expect("a constant has a name")
                        ),
                    ));
                }
                r::visit::Node::Expr(r::Expr::SystemVariable { name_path, .. }) => {
                    return Err(Error::bigquery_restriction(
                        None,
                        format!(
                            "Invalid reference to system variable @@{}; in templated function {name}",
                            name_path.join(".")
                        ),
                    ));
                }
                _ => {}
            }
        }
        if body.value_collation().is_specified() {
            return Err(Error::invalid_clause_argument(
                Some(span),
                format!(
                    "Invalid function {name}\nCollation {} in return type of user-defined function body is not allowed",
                    functions::collation_debug(&body.value_collation()),
                ),
            ));
        }
        let body = match &function.signature().result {
            None => body,
            Some(ty) => analyzer
                .coerce_to_declared_return_type(body, ty, None)
                .map_err(|error| {
                    Error::analysis_of(
                        AnalysisKind::TypeMismatch,
                        Some(span),
                        format!(
                            "Invalid function {name}\nAnalysis of function \
                             Templated_SQL_Function:{name} failed:\n{}",
                            error.message()
                        ),
                    )
                })?,
        };
        self.next_column_id = analyzer.next_column_id;
        let result = Some(body.ty().clone());
        function.specialize_sql_body(r::FunctionSignature { arguments, result }, body)
    }
}

fn nested_function_failure(message: &str) -> std::borrow::Cow<'_, str> {
    match message.split_once('\n') {
        Some((invalid, failure))
            if invalid.starts_with("Invalid function ")
                && failure.rsplit('\n').next().is_some_and(|last| {
                    last.starts_with("Analysis of function Templated_SQL_Function:")
                }) =>
        {
            format!("{failure}\n{invalid}").into()
        }
        _ => message.into(),
    }
}
