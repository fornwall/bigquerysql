use crate::analyzer::functions::named::{named_argument_value, tvf_argument_name};
use crate::analyzer::types::type_is_assignable;
use crate::analyzer::{Analyzer, Scope};
use crate::ascii::{EqIgnoreCase as _, NameSet};
use crate::ast::{self, ProcedureParameterMode};
use crate::bigquery::temporary_table::is_empty_path;
use crate::error::{AnalysisKind, Error, Result, Span};
use crate::resolved as r;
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
        check_call_argument_kinds(&ast.args)?;
        check_output_arguments(&ast.args, &signature.arguments)?;
        for argument in &ast.args {
            let expr = argument_expression(argument);
            self.read_stored_bodies(Vec::new(), ast::visit::Node::Expr(expr))
                .map_err(|error| error.in_a_script_step_at(argument.span))?;
        }
        let mut argument_list = Vec::with_capacity(expected);
        for (argument, parameter) in ast.args.iter().zip(&signature.arguments) {
            argument_list.push(self.resolve_call_argument(
                argument_expression(argument),
                argument.span,
                parameter,
            )?);
        }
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
        check_call_argument_kinds(&ast.args)?;
        check_argument_names(&ast.args, &signature.arguments)?;
        check_output_arguments(&ast.args, &signature.arguments)?;
        let mut argument_list = Vec::with_capacity(ast.args.len());
        for (argument, parameter) in ast.args.iter().zip(&signature.arguments) {
            let value = named_argument_value(argument_expression(argument));
            argument_list.push(self.resolve_call_argument(value, argument.span, parameter)?);
        }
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

    fn resolve_call_argument(
        &mut self,
        expr: &ast::Expr,
        span: Span,
        parameter: &r::ProcedureSignatureArgument,
    ) -> Result<r::CallArgument> {
        let Some(target) = &parameter.ty else {
            return Err(Error::unsupported(
                "calling a procedure with an ANY TYPE parameter",
            ));
        };
        let variable = variable_name(expr);
        let resolved = self.resolve_expr_in("CALL argument", expr, &Scope::default());
        let resolved = match variable {
            Some(name) if is_output(parameter) => {
                output_variable(name, resolved, parameter, target, span)?
            }
            _ => resolved?,
        };
        Ok(r::CallArgument {
            expr: match parameter.mode {
                ProcedureParameterMode::Out => resolved,
                _ => self.assign_written_expression(resolved, expr, target)?,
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

/// An argument with a name has that of the parameter in its place.
fn check_argument_names(
    arguments: &[ast::TvfArgument],
    parameters: &[r::ProcedureSignatureArgument],
) -> Result<()> {
    let mut after_a_name = false;
    for (argument, parameter) in arguments.iter().zip(parameters) {
        match tvf_argument_name(argument) {
            Some(name) if !name.name.eq_ignore_case(&parameter.name) => {
                reject!(name.span, "Unrecognized procedure argument: {}", name.name);
            }
            Some(_) => after_a_name = true,
            None if after_a_name => reject!(
                argument.span,
                "Positional arguments must appear before named arguments"
            ),
            None => {}
        }
    }
    Ok(())
}

/// Each argument for an `OUT` or `INOUT` parameter names a variable, and no two the same one.
fn check_output_arguments(
    arguments: &[ast::TvfArgument],
    parameters: &[r::ProcedureSignatureArgument],
) -> Result<()> {
    let mut variables = NameSet::default();
    for (argument, parameter) in arguments.iter().zip(parameters) {
        if !is_output(parameter) {
            continue;
        }
        let Some(name) = variable_name(argument_expression(argument)) else {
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

fn check_call_argument_kinds(arguments: &[ast::TvfArgument]) -> Result<()> {
    for argument in arguments {
        let kind = match &argument.value {
            ast::TvfArgumentValue::Expr(_) => continue,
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
    Ok(())
}

fn argument_expression(argument: &ast::TvfArgument) -> &ast::Expr {
    let ast::TvfArgumentValue::Expr(expr) = &argument.value else {
        unreachable!("CALL argument kinds were checked before expression resolution");
    };
    expr
}
