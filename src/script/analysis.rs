//! The dry run of a script, and the check of the body of a procedure, against a catalog.

use std::sync::Arc;

use super::steps::{
    StepAnalyzer, StepContext, StepEvaluator, analyze_procedure_body, analyze_steps,
    drops_temporary_function, remove_temporary_function,
};
use super::temporary_function::TemporaryFunction;
use super::variables::Variables;
use super::{declares_temporary_function, lone_statement};
use crate::analysis::Analysis;
use crate::analyzer::ddl::procedure::check_script_step;
use crate::analyzer::known_value;
use crate::analyzer::request::read_snapshot_times;
use crate::analyzer::standalone::analyze_expression;
use crate::ascii::AsciiCase as _;
use crate::ast::{self, StatementKind as S, visit::Node};
use crate::bigquery::object_name::{name_error, reads_session_table, routine_project_error};
use crate::bigquery::post_resolver::result_name_with_slash;
use crate::bigquery::script_evaluation::{ExpressionEvaluation, expression_evaluation};
use crate::catalog::{
    Catalog, ConstantEvaluation, ConstantEvaluator, ProcedureBody, evaluated_constant,
};
use crate::error::{AnalysisKind, Error, Result, Span, stored_body};
use crate::options::AnalyzeOptions;
use crate::resolved as r;
use crate::service::analyze_request;
use crate::types::Type;

/// Analyzes a request as BigQuery's dry run does, which may be a script, and returns the analysis of
/// the statement whose result the request returns.
///
/// The dry run of a script ends before a step that depends on what a run does, such as an `IF` or a
/// statement after a `CREATE TABLE`. It is accepted then, without an analysis to return.
///
/// The calling thread must provide [`crate::REQUIRED_STACK_SIZE`] bytes of stack.
///
/// ```
/// use bigquerysql::service::analyze_script;
/// use bigquerysql::{AnalyzeOptions, SimpleCatalog, Type, parse_script};
///
/// let sql = "DECLARE total NUMERIC DEFAULT 1; SELECT total * 2 AS doubled";
/// let (catalog, options) = (SimpleCatalog::new(), AnalyzeOptions::default());
/// let answer = analyze_script(&parse_script(sql)?, sql, &catalog, &options)?.unwrap();
/// assert_eq!(answer.output_columns().unwrap()[0].column.ty, Type::Numeric);
///
/// let sql = "DECLARE total STRING(3); SET total = 'four'";
/// let error = analyze_script(&parse_script(sql)?, sql, &catalog, &options).unwrap_err();
/// assert_eq!(error.message(), "STRING(3) has maximum length 3 but got a value with length 4");
/// # Ok::<(), bigquerysql::Error>(())
/// ```
pub fn analyze_script(
    script: &ast::Script,
    sql: &str,
    catalog: &dyn Catalog,
    options: &AnalyzeOptions,
) -> Result<Option<Analysis>> {
    let mut analyzer = CatalogAnalyzer {
        sql,
        catalog,
        options: options.clone(),
        invalid_project: None,
    };
    let statements = &script.statements;
    if let [statement] = &statements[..]
        && matches!(statement.kind, S::Call(_) | S::CreateProcedure(_))
    {
        return analyzer.analyze_lone(statement);
    }
    if statements.is_empty() {
        crate::parse(sql)?;
    }
    let names: Vec<_> = (options.variables.iter()).map(|it| &*it.name).collect();
    super::validate(script, sql, &names)?;
    if let Some((declarations, statement)) = lone_statement(statements) {
        for declaration in declarations {
            if let S::CreateFunction(create) = &declaration.kind {
                analyzer.declare_function(declaration, create)?;
            }
        }
        return analyzer.analyze_lone(statement);
    }
    if statements.iter().all(declares_temporary_function) {
        reject!("CREATE TEMPORARY FUNCTION statements must be followed by an actual query.");
    }
    analyzer.options.in_script_or_session = true;
    analyze_steps(statements, sql, StepContext::default(), &mut analyzer)
        .map_err(|error| error.with_source(sql))
}

/// Checks the steps in the body of a procedure that is created in strict mode.
pub(crate) fn check_procedure_body(
    body: &ProcedureBody<'_>,
    catalog: &dyn Catalog,
    options: &AnalyzeOptions,
) -> Result<()> {
    let mut analyzer = CatalogAnalyzer {
        sql: body.sql,
        catalog,
        options: AnalyzeOptions {
            variables: Variables::default(),
            temporary_functions: Vec::new(),
            in_script_or_session: false,
            follows_temporary_function: false,
            in_procedure_body: true,
            ..options.clone()
        },
        invalid_project: routine_project_error(body.name_path),
    };
    analyze_procedure_body(body, &mut analyzer)
        .map_err(|error| error.of_procedure_body(body.sql, body.steps.span.start))
}

struct CatalogAnalyzer<'a> {
    sql: &'a str,
    catalog: &'a dyn Catalog,
    /// With the variables and the temporary functions of the step.
    options: AnalyzeOptions,
    /// What is wrong with the project of the procedure whose body the steps are, in which its
    /// queries run.
    invalid_project: Option<String>,
}

impl StepEvaluator for CatalogAnalyzer<'_> {
    type Error = Error;

    fn variables(&mut self) -> &mut Variables {
        &mut self.options.variables
    }

    fn expression(
        &mut self,
        expression: &ast::Expr,
        target: Option<&Type>,
    ) -> Result<(Type, Option<r::Value>)> {
        let written = expression.unparenthesized();
        let (mut value, mut folds) = (Ok(None), false);
        let mut fold = |resolved: &r::Expr| {
            folds = expression_evaluation(resolved) == ExpressionEvaluation::Fold;
            if folds {
                value = self.value(resolved);
            }
            matches!(value, Ok(Some(_)))
        };
        let (sql, catalog, options) = (self.sql, self.catalog, &self.options);
        let names = if options.in_procedure_body {
            let node = Node::Expr(written);
            read_snapshot_times(node, sql, catalog, options)
                .and_then(|()| name_error(node, false).map_or(Ok(()), Err))
        } else {
            Ok(())
        };
        let analysis = names.and_then(|()| {
            analyze_expression(written, sql, catalog, options, target, Some(&mut fold))
        });
        // What folds is not run as a query of the project.
        let project = if folds { Ok(()) } else { self.check_project() };
        let analysis = project
            .and(analysis)
            .map_err(|error| self.query_error(error, expression.span()))?;
        let unknown = self.options.in_procedure_body.then_some(r::Value::Null);
        Ok((analysis.expression().ty().clone(), value?.or(unknown)))
    }
}

impl StepAnalyzer for CatalogAnalyzer<'_> {
    type Answer = Analysis;

    fn statement(
        &mut self,
        statement: &ast::Statement,
        answer: &mut Option<Analysis>,
    ) -> Result<()> {
        match &statement.kind {
            S::SystemVariableAssignment(_) => {}
            S::CreateFunction(create) if create.scope == ast::CreateScope::Temporary => {
                let project = self.check_project();
                project.map_err(|error| self.query_error(error, statement.span))?;
                self.declare_function(statement, create)?;
            }
            _ if drops_temporary_function(statement, false) => {
                let functions = &mut self.options.temporary_functions;
                remove_temporary_function(statement, self.sql, |name| {
                    let declared = functions.len();
                    functions.retain(|function| !function.name_path[0].eq_ignore_case(name));
                    functions.len() < declared
                })?;
                self.options.follows_temporary_function = !functions.is_empty();
            }
            _ if reads_session_table(statement) => *answer = None,
            _ => {
                let checked = if self.options.in_procedure_body {
                    Ok(())
                } else {
                    check_script_step(statement, self.sql)
                };
                let analysis = checked
                    .and_then(|()| self.check_project())
                    .and_then(|()| self.analyze(statement))
                    .map_err(|error| match statement.kind {
                        S::Call(_) | S::CreateProcedure(_) => self.routine_error(error, statement),
                        _ => self.query_error(error, statement.span),
                    })?;
                *answer = Some(analysis);
            }
        }
        Ok(())
    }
}

impl CatalogAnalyzer<'_> {
    fn analyze(&self, statement: &ast::Statement) -> Result<Analysis> {
        let analysis = analyze_request(statement, self.sql, self.catalog, &self.options)?;
        result_name_with_slash(analysis.statement())?;
        Ok(analysis)
    }

    fn analyze_lone(&self, statement: &ast::Statement) -> Result<Option<Analysis>> {
        let analysis = self
            .analyze(statement)
            .map_err(|error| match statement.kind {
                S::Call(_) | S::CreateProcedure(_) => {
                    self.routine_error(error, statement).with_source(self.sql)
                }
                _ => error,
            });
        analysis.map(Some)
    }

    fn check_project(&self) -> Result<()> {
        match &self.invalid_project {
            Some(message) => Err(Error::analysis(AnalysisKind::InvalidValue, message)),
            None => Ok(()),
        }
    }

    /// The value of an expression that a dry run evaluates, if the catalog evaluates it.
    fn value(&self, resolved: &r::Expr) -> Result<Option<r::Value>> {
        if let Some(value) = known_value(resolved, &self.options) {
            return Ok(Some(value.clone()));
        }
        Ok(
            match evaluated_constant(self.catalog, resolved, ConstantEvaluator::Request)? {
                ConstantEvaluation::Evaluated(value) => Some(value),
                ConstantEvaluation::EvaluationError(_) | ConstantEvaluation::NotEvaluated => None,
            },
        )
    }

    /// The error of a query or an expression at `at`.
    fn query_error(&self, error: Error, at: Span) -> Error {
        let error = error.of_query_in_script(at);
        if self.options.in_procedure_body {
            error.prefixed("Query error: ")
        } else {
            error
        }
    }

    /// The error of a `CALL` or a `CREATE PROCEDURE`.
    fn routine_error(&self, error: Error, statement: &ast::Statement) -> Error {
        let error = error.of_script_step(statement.span);
        if !self.options.in_procedure_body {
            return error;
        }
        match error.analysis_kind() {
            // No query is at fault if there is no such procedure, or none in the language.
            Some(AnalysisKind::Invalid | AnalysisKind::NameNotFound) => error,
            _ => error.prefixed("Query error: "),
        }
    }

    fn declare_function(
        &mut self,
        statement: &ast::Statement,
        create: &ast::CreateFunctionStatement,
    ) -> Result<()> {
        let options = AnalyzeOptions {
            in_script_or_session: true,
            ..self.options.clone()
        };
        let analysis =
            analyze_request(statement, self.sql, self.catalog, &options).map_err(|error| {
                match error.span() {
                    Some(span) if span != create.declaration.name.span => {
                        stored_body::function_error(error)
                    }
                    _ => error,
                }
            })?;
        let r::Statement::CreateFunction(created) = analysis.into_statement() else {
            unreachable!("CREATE FUNCTION resolves to itself");
        };
        let function = TemporaryFunction::new(created)?;
        let name = &function.definition.name_path[0];
        if options.temporary_function(name).is_some() {
            if self.options.in_script_or_session || self.options.in_procedure_body {
                reject!(statement.span, "Redefinition of function {name}");
            }
            reject!(
                "SQL functions with the same name but different signatures are currently \
                 unsupported; found {name}"
            );
        }
        self.options.follows_temporary_function = true;
        self.options.temporary_functions.push(Arc::new(function));
        Ok(())
    }
}
