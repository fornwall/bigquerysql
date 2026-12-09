use crate::analyzer::{Analyzer, ExprContext, Scope};
use crate::ascii::EqIgnoreCase as _;
use crate::ast;
use crate::error::{Error, Result};
use crate::resolved as r;

const CALL_ARGUMENT_CLAUSE: &str = "CALL argument";

impl Analyzer<'_> {
    pub(super) fn resolve_call(&mut self, ast: &ast::CallStatement) -> Result<r::Statement> {
        let path = crate::analyzer::name_strs(&ast.name);
        if let Some(procedure) = r::SystemProcedure::from_path(&path) {
            return self.resolve_system_call(ast, procedure);
        }
        let Some(procedure) =
            crate::analyzer::catalog_hit(self.catalog.find_procedure(&path), Some(ast.name.span))?
        else {
            return Err(Error::name_not_found(
                Some(ast.name.span),
                format!("Procedure is not found: {}", ast.name.to_sql()),
            ));
        };
        let signature = procedure.signature().clone();
        let expected = signature.arguments.len();
        if ast.args.len() != expected {
            return Err(Error::no_matching_signature(
                Some(ast.name.span),
                format!(
                    "Procedure {} expects {expected} argument(s), {} provided",
                    ast.name.to_sql(),
                    ast.args.len()
                ),
            ));
        }
        check_call_argument_kinds(&ast.args)?;
        for written in &ast.args {
            if let ast::TvfArgumentValue::Expr(expr) = &written.value {
                self.read_stored_bodies(Vec::new(), ast::visit::Node::Expr(expr))
                    .map_err(|rejection| rejection.in_a_script_step_at(written.span))?;
            }
        }
        let mut argument_list = Vec::with_capacity(expected);
        for (written, parameter) in ast.args.iter().zip(&signature.arguments) {
            argument_list.push(self.resolve_call_argument(
                argument_expression(written),
                written.span,
                parameter,
            )?);
        }
        Ok(r::Statement::Call(r::CallStmt {
            hint_list: Vec::new(),
            system_procedure: None,
            procedure_name_path: procedure.name_path().to_vec(),
            signature,
            argument_list,
        }))
    }

    fn resolve_system_call(
        &mut self,
        ast: &ast::CallStatement,
        procedure: r::SystemProcedure,
    ) -> Result<r::Statement> {
        if !procedure.accepts_arity(ast.args.len()) {
            return Err(Error::no_matching_signature(
                Some(ast.name.span),
                format!(
                    "Procedure {} expects {} argument(s), {} provided",
                    ast.name.to_sql(),
                    procedure.expected_arity(),
                    ast.args.len()
                ),
            ));
        }
        check_call_argument_kinds(&ast.args)?;
        let signature = procedure.signature(ast.args.len());
        let mut argument_list = Vec::with_capacity(ast.args.len());
        for (written, parameter) in ast.args.iter().zip(&signature.arguments) {
            if let Some(name) = crate::analyzer::functions::named::written_argument_name(written)
                && !name.name.eq_ignore_case(&parameter.name)
            {
                return Err(Error::invalid_clause(
                    Some(name.span),
                    format!("Unrecognized procedure argument: {}", name.name),
                ));
            }
            let value = crate::analyzer::functions::named::named_argument_value(
                argument_expression(written),
            );
            argument_list.push(self.resolve_call_argument(value, written.span, parameter)?);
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
        span: crate::Span,
        parameter: &r::ProcedureSignatureArgument,
    ) -> Result<r::CallArgument> {
        let variable = written_variable_name(expr);
        let written_back = matches!(
            parameter.mode,
            r::ProcedureArgumentMode::Out | r::ProcedureArgumentMode::InOut
        );
        if written_back && variable.is_none() {
            return Err(Error::invalid_clause(
                Some(span),
                "Procedure OUT/INOUT argument must be a variable",
            ));
        }
        let r::ProcedureArgumentKind::Scalar(target) = &parameter.kind else {
            return Err(Error::unsupported(
                "calling a procedure whose parameter is templated or a relation",
            ));
        };
        let resolved = self.in_context(ExprContext::clause(CALL_ARGUMENT_CLAUSE), |analyzer| {
            analyzer.resolve_expr(expr, &Scope::empty())
        })?;
        Ok(r::CallArgument {
            expr: self.assign_written_expression(resolved, expr, target)?,
            mode: parameter.mode,
            variable,
        })
    }
}

fn check_call_argument_kinds(arguments: &[ast::TvfArgument]) -> Result<()> {
    for argument in arguments {
        let kind = match &argument.value {
            ast::TvfArgumentValue::Expr(_) => continue,
            ast::TvfArgumentValue::Table(_) => "Table",
            ast::TvfArgumentValue::Model(_) => "Model",
            ast::TvfArgumentValue::Connection(_) => "Connection",
            ast::TvfArgumentValue::Descriptor(_) => "Descriptor",
            ast::TvfArgumentValue::Graph(_) => {
                return Err(Error::unsupported("graph arguments to CALL"));
            }
        };
        return Err(Error::invalid_clause_argument(
            Some(argument.span),
            format!("{kind} typed procedure argument is not supported"),
        ));
    }
    Ok(())
}

fn argument_expression(argument: &ast::TvfArgument) -> &ast::Expr {
    let ast::TvfArgumentValue::Expr(expr) = &argument.value else {
        unreachable!("CALL argument kinds were checked before expression resolution");
    };
    expr
}

fn written_variable_name(expr: &ast::Expr) -> Option<String> {
    match expr.unparenthesized() {
        ast::Expr::Path(path) if path.names.len() == 1 => Some(path.names[0].name.clone()),
        _ => None,
    }
}
