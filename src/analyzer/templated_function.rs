use std::sync::Arc;

use super::ddl::function::{FunctionArgument, is_value_table_schema};
use super::expr::call::{UnresolvedCall, user_defined_call};
use super::{Analyzer, functions};
use crate::ascii::NameSet;
use crate::ast::visit::Node;
use crate::bigquery::deferred_errors::Before;
use crate::bigquery::post_resolver;
use crate::bigquery::routine_language::SQL;
use crate::catalog::{
    Column, SimpleTableValuedFunction, TableValuedFunction, TableValuedFunctionArgument,
    TableValuedFunctionArgumentKind, TableValuedFunctionSignature, TemplatedFunctionBody,
};
use crate::error::{AnalysisKind, Error, Result, Span};
use crate::function::{ResolvedFunctionBody, SimpleFunction, UserDefinedFunction};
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

/// A template as BigQuery names it in an error about a call.
struct Named<'a> {
    /// The name as the call writes it.
    written: &'a str,
    /// What BigQuery calls the function where its body fails.
    described: String,
    /// `function` or `table-valued function`.
    noun: &'static str,
}

impl Named<'_> {
    fn function(written: &str) -> Named<'_> {
        Named {
            written,
            described: format!("Templated_SQL_Function:{written}"),
            noun: "function",
        }
    }

    fn invalid(&self) -> String {
        format!("Invalid {} {}", self.noun, self.written)
    }

    fn failed(&self) -> String {
        format!("Analysis of {} {} failed", self.noun, self.described)
    }

    /// The error of a call at `span` whose body fails with `error`. An object that the body does
    /// not find is reported as if the statement named it.
    fn body_error(&self, span: Span, error: Error) -> Error {
        let is_missing_object = matches!(
            error.analysis_kind(),
            Some(AnalysisKind::TableNotFound | AnalysisKind::CatalogFailure)
        ) && error.object_path().is_some();
        if error.is_unsupported() || is_missing_object {
            return error;
        }
        let failure = nested_function_failure(error.message());
        invalid!(span, "{}\n{failure}\n{}", self.invalid(), self.failed())
    }
}

impl<'a> Analyzer<'a> {
    /// Matches a call of the SQL template `function`, whose arguments are resolved as `args`.
    pub(super) fn resolve_templated_function_call(
        &mut self,
        function: &Arc<dyn UserDefinedFunction>,
        call: &UnresolvedCall<'_>,
        args: Vec<r::Expr>,
    ) -> Result<functions::ResolvedCall> {
        let args = self.bind_user_defined_arguments(&**function, call, args)?;
        let named = Named::function(&call.name);
        self.reject_recursive_template(&function.name_path, "function", &named, call.span)?;
        let specializations = &self.templated_functions.specializations;
        let known = specializations.iter().find(|[template, specialized]| {
            let mut arguments = specialized.signature.arguments.iter().zip(&args);
            Arc::ptr_eq(template, function)
                && arguments.all(|(argument, arg)| argument.ty.as_ref() == Some(arg.ty()))
        });
        let specialized = match known {
            Some([_, specialized]) => Arc::clone(specialized),
            None => {
                let specialized =
                    self.specialize_template(&**function, &named, call.span, &args)?;
                let specializations = &mut self.templated_functions.specializations;
                specializations.push([Arc::clone(function), Arc::clone(&specialized)]);
                specialized
            }
        };
        user_defined_call(specialized, args)
    }

    fn reject_recursive_template(
        &self,
        path: &[String],
        object_type: &str,
        named: &Named<'_>,
        span: Span,
    ) -> Result<()> {
        let resolving = &self.templated_functions.resolving;
        if resolving.iter().any(|outer| ascii::same_names(outer, path)) {
            reject!(
                span,
                "The {object_type} {} is recursive\n{}",
                named.described,
                named.invalid()
            );
        }
        Ok(())
    }

    /// An analyzer of the body of the template with this name path.
    fn analyzer_of_template<'t, Body>(
        &self,
        path: &[String],
        template: &TemplatedFunctionBody<'t, Body>,
        root: Node<'t>,
    ) -> Analyzer<'t>
    where
        'a: 't,
    {
        let mut analyzer = Analyzer::new(self.catalog, template.source, root, self.analyze_options);
        analyzer.defers_body = true;
        analyzer.templated_functions.default_project = template.default_project;
        analyzer.recursion = self.recursion.clone();
        analyzer.next_column_id = self.next_column_id;
        let resolving = &mut analyzer.templated_functions.resolving;
        resolving.clone_from(&self.templated_functions.resolving);
        resolving.push(path.to_vec());
        analyzer
    }

    fn specialize_template(
        &mut self,
        function: &dyn UserDefinedFunction,
        named: &Named<'_>,
        span: Span,
        args: &[r::Expr],
    ) -> Result<Arc<dyn UserDefinedFunction>> {
        let template = function
            .templated_body()
            .expect("the caller selected a SQL template");
        let mut arguments = function.signature.arguments.clone();
        for (argument, arg) in arguments.iter_mut().zip(args) {
            argument.ty = Some(arg.ty().clone());
        }
        let root = Node::Expr(template.body);
        let mut analyzer = self.analyzer_of_template(&function.name_path, &template, root);
        // Without what is known already, a chain of templates that each call the two before it would
        // resolve the first of them as often as there are ways to reach it.
        let known = &mut self.templated_functions.specializations;
        analyzer.templated_functions.specializations = std::mem::take(known);
        let body_arguments: Vec<_> = (arguments.iter().zip(args))
            .map(|(argument, arg)| {
                let kind = TableValuedFunctionArgumentKind::Scalar(arg.ty().clone());
                body_argument(argument.name.clone(), kind)
            })
            .collect();
        let body = analyzer
            .resolve_function_body_expression(&body_arguments, template.body)
            .map_err(|error| named.body_error(span, error))?;
        reject_variables(r::visit::Node::Expr(&body), named.written)?;
        if body.value_collation().is_specified() {
            reject!(
                span,
                "{}\nCollation {} in return type of user-defined function body is not allowed",
                named.invalid(),
                functions::collation_debug(&body.value_collation())
            );
        }
        let body = match &function.signature.result {
            None => body,
            Some(ty) => analyzer
                .coerce_to_declared_return_type(body, ty, None)
                .map_err(|error| {
                    let (invalid, failed) = (named.invalid(), named.failed());
                    let message = format!("{invalid}\n{failed}:\n{}", error.message());
                    Error::type_mismatch(span, message)
                })?,
        };
        self.next_column_id = analyzer.next_column_id;
        self.templated_functions.specializations = analyzer.templated_functions.specializations;
        let result = Some(body.ty().clone());
        function.specialize_sql_body(SimpleFunction {
            signature: r::FunctionSignature { arguments, result },
            resolved_body: Some(ResolvedFunctionBody {
                expr: body,
                aggregate_expression_list: Vec::new(),
            }),
            ..function.definition().clone()
        })
    }

    /// The function that a call of the SQL template `function` with `arguments` resolves to.
    pub(super) fn specialize_table_function(
        &mut self,
        function: &dyn TableValuedFunction,
        template: &TemplatedFunctionBody<'_, ast::Query>,
        tvf: &ast::Tvf,
        arguments: &[r::TvfArgument],
    ) -> Result<Arc<dyn TableValuedFunction>> {
        let written = tvf.name.to_sql();
        let named = Named {
            written: &written,
            described: tvf.name.name_strs().join("."),
            noun: "table-valued function",
        };
        self.reject_recursive_template(&function.name_path, "table function", &named, tvf.span)?;
        let declared = &function.signature.arguments;
        let specialized: Vec<_> = (declared.iter().zip(arguments))
            .map(|(declared, argument)| {
                let kind = match argument {
                    r::TvfArgument::Expr(value) => {
                        TableValuedFunctionArgumentKind::Scalar(value.ty().clone())
                    }
                    r::TvfArgument::Relation(table) => {
                        TableValuedFunctionArgumentKind::RelationWithSchema(table.schema.clone())
                    }
                    r::TvfArgument::Omitted | r::TvfArgument::Model(_) => declared.kind.clone(),
                };
                TableValuedFunctionArgument {
                    kind,
                    ..declared.clone()
                }
            })
            .collect();
        let body_arguments: Vec<_> = (specialized.iter())
            .map(|argument| {
                let name = argument.name.clone().unwrap_or_default();
                body_argument(name, argument.kind.clone())
            })
            .collect();
        let root = Node::Query(template.body);
        let mut analyzer = self.analyzer_of_template(&function.name_path, template, root);
        let body = analyzer
            .resolve_table_function_body(
                template.body.span,
                template.body,
                &body_arguments,
                function.signature.result.clone(),
            )
            .map_err(|error| named.body_error(tvf.span, error))?;
        reject_variables(r::visit::Node::Scan(&body.query), named.written)?;
        self.next_column_id = analyzer.next_column_id;
        let Some(schema) = body.schema else {
            reject!(
                tvf.span,
                "{}\n{}:\nFunction body is missing one or more explicit output column names",
                named.invalid(),
                named.failed()
            );
        };
        let mut stored = r::Statement::CreateTableFunction(r::CreateTableFunctionStmt {
            name_path: function.name_path.clone(),
            create_mode: r::CreateMode::CreateDefault,
            signature: function.signature.clone(),
            has_explicit_return_schema: false,
            option_list: Vec::new(),
            language: SQL.to_owned(),
            code: String::new(),
            query: Some(body.query),
            output_column_list: body.output,
            is_value_table: is_value_table_schema(&schema),
            sql_security: ast::SqlSecurity::Unspecified,
        });
        if !self.defers_body {
            let error = repeated_column(&named.described, &schema)
                .or_else(|| analyzer.stored_body_error(&mut stored));
            self.deferred_errors.defer(Before::Query, error);
        }
        let r::Statement::CreateTableFunction(stored) = stored else {
            unreachable!("the rules on a statement keep its kind");
        };
        let signature = TableValuedFunctionSignature {
            arguments: specialized,
            result: Some(schema),
        };
        let definition = SimpleTableValuedFunction {
            resolved_body: stored.query,
            ..SimpleTableValuedFunction::new(&function.name_path, signature)
        };
        function.specialize_sql_body(definition, stored.output_column_list)
    }

    /// The first rule that a stored body, which this analyzer resolved, breaks where a statement
    /// reads it.
    fn stored_body_error(self, stored: &mut r::Statement) -> Option<Error> {
        let options = crate::AnalyzeOptions {
            is_stored_definition: true,
            ..self.analyze_options.clone()
        };
        let context = post_resolver::Context {
            options: &options,
            catalog: self.catalog,
            request_catalog: None,
            root: post_resolver::AnalysisRoot::Statement,
            uses: self.uses,
            contents: post_resolver::Contents::of(stored),
            hints: &[],
        };
        post_resolver::validate(stored, context, self.deferred_errors).err()
    }
}

fn body_argument(name: String, kind: TableValuedFunctionArgumentKind) -> FunctionArgument {
    FunctionArgument {
        name,
        kind,
        argument_kind: r::ArgumentKind::Scalar,
    }
}

/// The error for a call whose result has columns of one name.
fn repeated_column(function: &str, schema: &[Column]) -> Option<Error> {
    let (mut seen, mut repeated) = (NameSet::default(), NameSet::default());
    let mut names = Vec::new();
    for Column { name, .. } in schema {
        if !seen.insert(name) && repeated.insert(name) {
            names.push(&**name);
        }
    }
    (!names.is_empty()).then(|| {
        let names = names.join(", ");
        invalid!("Duplicate column name(s) found in tvf '{function}': {names}")
    })
}

fn reject_variables(body: r::visit::Node<'_>, function: &str) -> Result<()> {
    for node in body.descendants() {
        match node {
            r::visit::Node::Expr(r::Expr::Constant { constant, .. }) => {
                reject!(
                    "Invalid reference to script variable {}; in templated function {function}",
                    constant.name
                );
            }
            r::visit::Node::Expr(r::Expr::SystemVariable { name: variable, .. }) => {
                reject!(
                    "Invalid reference to system variable @@{variable}; in templated function \
                     {function}"
                );
            }
            _ => {}
        }
    }
    Ok(())
}

/// The failure of a template that the body of another calls, whose lines come first.
fn nested_function_failure(message: &str) -> std::borrow::Cow<'_, str> {
    let is_invalid = |line: &str| {
        line.starts_with("Invalid function ") || line.starts_with("Invalid table-valued function ")
    };
    let is_failed = |line: &str| {
        line.starts_with("Analysis of function Templated_SQL_Function:")
            || line.starts_with("Analysis of table-valued function ")
    };
    match message.split_once('\n') {
        Some((invalid, failure))
            if is_invalid(invalid) && failure.rsplit('\n').next().is_some_and(is_failed) =>
        {
            format!("{failure}\n{invalid}").into()
        }
        _ => message.into(),
    }
}
