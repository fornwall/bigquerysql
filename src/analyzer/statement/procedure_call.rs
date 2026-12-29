use crate::analyzer::functions::named::{named_argument_value, tvf_argument_name};
use crate::analyzer::types::type_is_assignable;
use crate::analyzer::{Analyzer, Scope};
use crate::ascii::{EqIgnoreCase as _, NameSet};
use crate::ast::{self, ProcedureParameterMode};
use crate::bigquery::temporary_table::is_empty_path;
use crate::error::{AnalysisKind, Error, Result, Span};
use crate::resolved as r;
use crate::stable_sort;
use crate::types::Type;

impl Analyzer<'_> {
    pub(super) fn resolve_call(&mut self, ast: &ast::CallStatement) -> Result<r::Statement> {
        let path = ast.name.name_strs();
        if let Some(procedure) = r::SystemProcedure::from_path(&path) {
            return self.resolve_system_call(ast, procedure);
        }
        let Some(procedure) =
            crate::analyzer::catalog_hit(self.catalog.find_procedure(&path), Some(ast.name.span))?
        else {
            if is_empty_path(&ast.name) {
                reject!(ast.name.span, "routine name cannot be empty");
            }
            return Err(Error::name_not_found(
                ast.name.span,
                format!("Procedure is not found: {}", ast.name.to_sql()),
            ));
        };
        let signature = procedure.signature;
        let expected = signature.arguments.len();
        if ast.args.len() != expected {
            return Err(argument_count_error(ast, &expected));
        }
        let arguments = bind_arguments(&ast.args, &signature.arguments)?;
        for argument in &arguments {
            self.read_stored_bodies(Vec::new(), ast::visit::Node::Expr(argument.value))
                .map_err(|error| error.in_a_script_step_at(argument.span))?;
        }
        let argument_list = self.resolve_procedure_arguments(arguments)?;
        Ok(r::Statement::Call(r::CallStmt {
            hint_list: Vec::new(),
            system_procedure: None,
            procedure_name_path: procedure.name_path,
            signature,
            argument_list,
        }))
    }

    fn resolve_system_call(
        &mut self,
        ast: &ast::CallStatement,
        procedure: r::SystemProcedure,
    ) -> Result<r::Statement> {
        let Some(signature) = procedure.signature(ast.args.len()) else {
            return Err(argument_count_error(ast, &procedure.expected_arity()));
        };
        let arguments = bind_arguments(&ast.args, &signature.arguments)?;
        let argument_list = self.resolve_procedure_arguments(arguments)?;
        Ok(r::Statement::Call(r::CallStmt {
            hint_list: Vec::new(),
            system_procedure: Some(procedure),
            procedure_name_path: procedure
                .name_path()
                .iter()
                .map(|part| (*part).to_owned())
                .collect(),
            signature,
            argument_list,
        }))
    }

    /// Resolves the arguments as they are written and returns them in the order of the parameters.
    fn resolve_procedure_arguments(
        &mut self,
        arguments: Vec<BoundArgument<'_>>,
    ) -> Result<Vec<r::CallArgument>> {
        let mut resolved = Vec::with_capacity(arguments.len());
        for argument in arguments {
            resolved.push((
                argument.position,
                self.resolve_procedure_argument(&argument)?,
            ));
        }
        stable_sort::sort_by_key(&mut resolved, |(position, _)| *position);
        Ok(resolved.into_iter().map(|(_, argument)| argument).collect())
    }

    fn resolve_procedure_argument(
        &mut self,
        argument: &BoundArgument<'_>,
    ) -> Result<r::CallArgument> {
        let &BoundArgument {
            parameter,
            value: expr,
            span,
            ..
        } = argument;
        let Some(target) = &parameter.ty else {
            return Err(Error::unsupported(
                "calling a procedure with an ANY TYPE parameter",
            ));
        };
        let variable = variable_name(expr);
        let in_step = |error: Error| error.in_a_script_step_at(expr.span());
        let resolved = self.resolve_expr_in("SELECT without FROM clause", expr, &Scope::default());
        let resolved = match variable {
            Some(name) if is_output(parameter) => {
                output_variable(name, resolved, parameter, target, span)?
            }
            _ => resolved.map_err(in_step)?,
        };
        Ok(r::CallArgument {
            expr: match parameter.mode {
                ProcedureParameterMode::Out => resolved,
                _ => self
                    .assign_written_expression(resolved, expr, target)
                    .map_err(in_step)?,
            },
            mode: parameter.mode,
            variable: variable.map(str::to_owned),
        })
    }
}

/// The variable `name`, which takes the value of the parameter once the procedure ends.
fn output_variable(
    name: &str,
    resolved: Result<r::Expr>,
    parameter: &r::ProcedureSignatureArgument,
    target: &Type,
    span: Span,
) -> Result<r::Expr> {
    let variable = resolved.map_err(|error| match error.analysis_kind() {
        Some(AnalysisKind::NameNotFound) => invalid!(span, "Undeclared variable: {name}"),
        _ => error,
    })?;
    if !type_is_assignable(target, variable.ty()) {
        reject!(
            span,
            "Variable {name} cannot be passed as output argument {}, for argument type {} cannot \
             be coerced to variable type {} when procedure exits",
            parameter.name,
            target.short_type_name(),
            variable.ty().short_type_name()
        );
    }
    Ok(variable)
}

fn is_output(parameter: &r::ProcedureSignatureArgument) -> bool {
    matches!(
        parameter.mode,
        ProcedureParameterMode::Out | ProcedureParameterMode::InOut
    )
}

fn variable_name(argument: &ast::Expr) -> Option<&str> {
    match argument.unparenthesized() {
        ast::Expr::Path(path) if path.names.len() == 1 => Some(&path.names[0].name),
        _ => None,
    }
}

/// An argument of a call with the parameter that takes it.
struct BoundArgument<'a> {
    parameter: &'a r::ProcedureSignatureArgument,
    /// The position of the parameter.
    position: usize,
    value: &'a ast::Expr,
    span: Span,
}

/// Finds the parameter of each argument: the one in its place, or the one that it names. There
/// are as many arguments as parameters.
fn bind_arguments<'a>(
    arguments: &'a [ast::TvfArgument],
    parameters: &'a [r::ProcedureSignatureArgument],
) -> Result<Vec<BoundArgument<'a>>> {
    let mut bound: Vec<BoundArgument<'_>> = Vec::with_capacity(arguments.len());
    let mut after_a_name = false;
    for (index, argument) in arguments.iter().enumerate() {
        let value = argument_expression(argument)?;
        let position = match tvf_argument_name(argument) {
            Some(name) => {
                after_a_name = true;
                let named = |parameter: &r::ProcedureSignatureArgument| {
                    name.name.eq_ignore_case(&parameter.name)
                };
                let Some(position) = parameters.iter().position(named) else {
                    reject!(name.span, "Unrecognized procedure argument: {}", name.name);
                };
                if bound.iter().any(|earlier| earlier.position == position) {
                    reject!(name.span, "Duplicate procedure argument: {}", name.name);
                }
                position
            }
            None if after_a_name => reject!(
                argument.span,
                "Positional arguments must appear before named arguments"
            ),
            None => index,
        };
        bound.push(BoundArgument {
            parameter: &parameters[position],
            position,
            value: named_argument_value(value),
            span: argument.span,
        });
    }
    check_output_arguments(arguments, &bound)?;
    Ok(bound)
}

/// Each argument for an `OUT` or `INOUT` parameter is the bare name of a variable, and no two the
/// same one.
fn check_output_arguments(
    arguments: &[ast::TvfArgument],
    bound: &[BoundArgument<'_>],
) -> Result<()> {
    let mut variables = NameSet::default();
    for (argument, bound) in arguments.iter().zip(bound) {
        if !is_output(bound.parameter) {
            continue;
        }
        let is_named = tvf_argument_name(argument).is_some();
        let Some(name) = variable_name(bound.value).filter(|_| !is_named) else {
            reject!(
                argument.span,
                "Procedure OUT/INOUT argument must be a variable"
            );
        };
        if !variables.insert(name) {
            reject!(
                argument.span,
                "A variable cannot be passed in multiple times as OUT/INOUT arguments: {name}"
            );
        }
    }
    Ok(())
}

fn argument_count_error(ast: &ast::CallStatement, expected: &dyn std::fmt::Display) -> Error {
    invalid!(
        ast.name.span,
        "Procedure {} expects {expected} argument(s), {} provided",
        ast.name.to_sql(),
        ast.args.len()
    )
}

fn argument_expression(argument: &ast::TvfArgument) -> Result<&ast::Expr> {
    let kind = match &argument.value {
        ast::TvfArgumentValue::Expr(expr) => return Ok(expr),
        ast::TvfArgumentValue::Table(_) => "Table",
        ast::TvfArgumentValue::Model(_) => "Model",
        ast::TvfArgumentValue::Connection(_) => "Connection",
        ast::TvfArgumentValue::Descriptor(_) => "Descriptor",
        ast::TvfArgumentValue::Graph(_) => "Graph",
    };
    reject!(
        argument.span,
        "{kind} typed procedure argument is not supported"
    );
}
