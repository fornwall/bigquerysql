use super::expr::{binary_operator_function, unary_operator_function};
use super::hint_or_option::{
    OPTION_CLAUSE, expected_type_failed_to_set, option_entries, unknown_option_message,
};
use super::{Analyzer, Scope, types};
use crate::ascii::{AsciiCase as _, EqIgnoreCase as _, NameSet};
use crate::ast;
use crate::bigquery::ddl_option::{self, OptionTarget};
use crate::bigquery::option_setting::{
    NOT_A_CONSTANT_EXPRESSION, failed_to_evaluate, failed_to_set, invalid_option_value,
    specified_more_than_once,
};
use crate::bigquery::routine_language;
use crate::error::{AnalysisKind, Error, Result, Span};
use crate::function::BuiltinFunction;
use crate::lexer::keyword::to_identifier_literal;
use crate::resolved as r;
use crate::types::Type;
use std::fmt::Write as _;

const STRICT_MODE: &str = "strict_mode";

impl Analyzer<'_> {
    /// Resolves a procedure's option values. Only a SQL procedure, `runs_sql`, requires its
    /// lower-case `strict_mode` to be written as a literal.
    pub(super) fn resolve_procedure_options(
        &mut self,
        list: Option<&ast::OptionsList>,
        runs_sql: bool,
    ) -> Result<Vec<r::ResolvedOption>> {
        let entries = option_entries(list);
        if runs_sql
            && let Some(entry) = entries
                .iter()
                .find(|entry| entry.name.name == STRICT_MODE && !may_be_literal(&entry.value))
        {
            return Err(Error::bigquery_restriction(
                Some(entry.value.span()),
                "strict_mode must be literal true or false",
            ));
        }
        entries
            .iter()
            .map(|entry| {
                let value = if entry.name.name.eq_ignore_case(STRICT_MODE) {
                    self.resolve_strict_mode(&entry.value)?
                } else {
                    reject_call_or_parameter(&entry.value)?;
                    self.resolve_option_value(&entry.value, OPTION_CLAUSE, true)?
                };
                Ok(r::ResolvedOption {
                    qualifier: None,
                    name: entry.name.name.clone(),
                    value,
                    assignment_op: entry.op,
                })
            })
            .collect()
    }

    fn resolve_strict_mode(&mut self, value: &ast::Expr) -> Result<r::Expr> {
        if let Some(error) = self.strict_mode_parameter_error(value) {
            return Err(error);
        }
        reject_call_or_parameter(value)?;
        let resolved = self
            .resolve_expr_in_clause(OPTION_CLAUSE, value, &Scope::default())
            .map_err(|mut error| {
                if error.analysis_kind().is_some() {
                    let _ = write!(error.message_mut(), "; {}", failed_to_set(STRICT_MODE));
                }
                error
            })?;
        let resolved = types::coerce_null(resolved, &Type::Bool, self.fold_env());
        let resolved = self.coerce_expr_to_type(
            resolved,
            &Type::Bool,
            types::CoercionMode::ImplicitCoercion,
            Some(value.span()),
            AnalysisKind::BigQueryRestriction,
            &|expected, found| expected_type_failed_to_set(expected, found, STRICT_MODE),
        )?;
        if reads_subquery(&resolved) {
            return Err(Error::bigquery_restriction(
                None,
                format!(
                    "{NOT_A_CONSTANT_EXPRESSION}; {}",
                    failed_to_set(STRICT_MODE)
                ),
            ));
        }
        Ok(resolved)
    }

    fn strict_mode_parameter_error(&self, value: &ast::Expr) -> Option<Error> {
        ast::visit::Node::Expr(value)
            .descendants()
            .find_map(|node| match node.as_expr()? {
                ast::Expr::NamedParameter { name, span } => Some(
                    if let crate::QueryParameters::Named(declared)
                    | crate::QueryParameters::UndeclaredNamed(declared) =
                        self.analyze_options.query_parameters()
                        && declared.get(&name.name).is_some()
                    {
                        Error::unsupported(
                            "a declared query parameter as a procedure's strict_mode, whose \
                             BigQuery error is not known",
                        )
                    } else {
                        Error::parameter_not_found(
                            Some(*span),
                            format!(
                                "Query parameter '{}' not found; {}",
                                name.name,
                                failed_to_set(STRICT_MODE)
                            ),
                        )
                    },
                ),
                ast::Expr::PositionalParameter { span, .. } => Some(Error::parameter_not_allowed(
                    Some(*span),
                    "Positional parameters are not supported",
                )),
                _ => None,
            })
    }

    /// Rejects `stmt`'s options as BigQuery does once it has resolved the statement: it reads
    /// each option's name and type in written order, then the parameters, sets each option in
    /// written order, rejecting a repeat, a value that is not a constant and a value its option
    /// does not take, and then checks the options against the procedure's language and `code`,
    /// its `AS` string.
    pub(super) fn reject_procedure_options(
        &self,
        stmt: &ast::CreateProcedureStatement,
        code: &str,
        options: &mut [r::ResolvedOption],
    ) -> Result<()> {
        let statement = stmt.span;
        let entries = option_entries(stmt.options.as_ref());
        for (entry, option) in entries.iter().zip(options.iter_mut()) {
            let Some(declared) = ddl_option::lookup(OptionTarget::Procedure, &entry.name.name)
            else {
                return Err(Error::script_step_restriction(
                    Some(entry.name.span),
                    unknown_option_message(&entry.name),
                ));
            };
            if declared.name == STRICT_MODE {
                continue;
            }
            option.value = self
                .coerce_option_value(
                    option.value.clone(),
                    &entry.name,
                    &entry.value,
                    declared,
                    OptionTarget::Procedure,
                )
                .map_err(as_script_step_restriction)?;
        }
        reject_unsupported_parameter(stmt)?;
        let mut set = NameSet::default();
        for (entry, option) in entries.iter().zip(options.iter()) {
            let message = if !set.insert(&entry.name.name) {
                specified_more_than_once(&entry.name.name, PROCEDURE_OPTIONS)
            } else if reads_subquery(&option.value) {
                format!(
                    "{NOT_A_CONSTANT_EXPRESSION}; {}",
                    failed_to_evaluate(&entry.name.name, PROCEDURE_OPTIONS)
                )
            } else {
                match option_value_error(stmt, &entry.name.name, &option.value)? {
                    Some(message) => message,
                    None => continue,
                }
            };
            return Err(Error::script_step_restriction(Some(statement), message));
        }
        let is_set = |name: &str| {
            options
                .iter()
                .any(|option| option.name.eq_ignore_case(name) && !option.value.is_null_literal())
        };
        let Some(language) = &stmt.language else {
            return match routine_language::spark_option_of_sql_procedure_error(is_set) {
                Some(message) => Err(Error::script_step_restriction(Some(statement), message)),
                None => Ok(()),
            };
        };
        if !is_set(ENGINE) {
            return Err(Error::script_step_restriction(
                Some(statement),
                format!(
                    "Missing engine option for language {}",
                    language.name.to_upper()
                ),
            ));
        }
        // `resolve_create_procedure` rejects a connection as unsupported before this check.
        debug_assert!(stmt.connection.is_none());
        let has_body = !code.is_empty();
        match routine_language::missing_spark_connection_error(&language.name, has_body, is_set) {
            Some(message) => Err(Error::invalid_option_value(None, message)),
            None => Err(Error::unsupported(
                "a Spark procedure whose option values BigQuery checks in ways this analyzer \
                 does not model",
            )),
        }
    }
}

fn reject_unsupported_parameter(stmt: &ast::CreateProcedureStatement) -> Result<()> {
    use ast::{FunctionParameterType, TemplatedTypeKind};
    for parameter in &stmt.parameters.parameters {
        let message = match &parameter.ty {
            FunctionParameterType::Simple(_) => continue,
            FunctionParameterType::Templated(ty) if ty.kind == TemplatedTypeKind::AnyType => {
                continue;
            }
            FunctionParameterType::Templated(ty) if ty.kind == TemplatedTypeKind::AnyString => {
                "ANY STRING argument type is not supported for SQL functions".to_owned()
            }
            FunctionParameterType::Templated(_) | FunctionParameterType::Table(_) => {
                let name = parameter.name.as_ref();
                let name = name.expect("resolution requires the name of every parameter");
                format!("Argument '{}' has an unsupported type", name.name)
            }
        };
        return Err(Error::script_step_restriction(Some(stmt.span), message));
    }
    Ok(())
}

const ENGINE: &str = "engine";

const PROCEDURE_OPTIONS: &str = "procedure OPTIONS";

fn as_script_step_restriction(error: Error) -> Error {
    error.reclassified_as(AnalysisKind::ScriptStepRestriction)
}

/// BigQuery's error for setting option `name` to `value`, which is a constant. A SQL
/// procedure's lower-case `strict_mode` is a literal the resolver has already checked.
fn option_value_error(
    stmt: &ast::CreateProcedureStatement,
    name: &str,
    value: &r::Expr,
) -> Result<Option<String>> {
    if stmt.body.is_some() && name == STRICT_MODE {
        return Ok(None);
    }
    let r::Expr::Literal { value, .. } = value else {
        return if name.eq_ignore_case(STRICT_MODE) || name.eq_ignore_case(ENGINE) {
            Err(Error::unsupported(
                "a procedure's strict_mode or engine option set to a value other than a literal, \
                 which BigQuery checks once evaluated",
            ))
        } else {
            Ok(None)
        };
    };
    Ok(match value {
        r::Value::Null => routine_language::null_procedure_option_error(name),
        r::Value::String(engine)
            if name.eq_ignore_case(ENGINE) && !engine.eq_ignore_case("SPARK") =>
        {
            Some(invalid_option_value(engine, name, PROCEDURE_OPTIONS))
        }
        _ => None,
    })
}

fn may_be_literal(value: &ast::Expr) -> bool {
    let value = value.unparenthesized();
    if matches!(value, ast::Expr::NullLiteral { .. }) {
        return false;
    }
    is_literal_value(value)
        || matches!(
            value,
            ast::Expr::Path(_)
                | ast::Expr::NamedParameter { .. }
                | ast::Expr::PositionalParameter { .. }
                | ast::Expr::SystemVariable { .. }
                | ast::Expr::ExpressionSubquery { .. }
        )
}

fn reads_subquery(value: &r::Expr) -> bool {
    r::visit::Node::Expr(value)
        .descendants()
        .any(|node| matches!(node.as_expr(), Some(r::Expr::SubqueryExpr(_))))
}

/// Rejects a value that calls a function or reads a parameter, neither of which BigQuery resolves
/// in a procedure's options.
fn reject_call_or_parameter(value: &ast::Expr) -> Result<()> {
    let call_or_parameter = ast::visit::Node::Expr(value)
        .descendants()
        .filter_map(ast::visit::Node::as_expr)
        .find(|expr| !calls_nothing(expr));
    Err(match call_or_parameter {
        None => return Ok(()),
        Some(
            ast::Expr::NamedParameter { span, .. } | ast::Expr::PositionalParameter { span, .. },
        ) => Error::bigquery_restriction(Some(*span), "Parameters are not supported"),
        Some(_) => match missing_function(value) {
            Some((name, span)) => {
                Error::bigquery_restriction(Some(span), format!("Function not found: {name}"))
            }
            None => Error::unsupported(
                "a procedure option value that calls a function or operator in a shape whose \
                 BigQuery error is not known (BigQuery resolves these values without its \
                 function catalog)",
            ),
        },
    })
}

fn calls_nothing(expr: &ast::Expr) -> bool {
    is_literal_value(expr)
        || matches!(
            expr,
            ast::Expr::Path(_)
                | ast::Expr::Parenthesized { .. }
                | ast::Expr::Cast { .. }
                | ast::Expr::ArrayConstructor { .. }
                | ast::Expr::StructConstructorWithParens { .. }
                | ast::Expr::StructConstructorWithKeyword { .. }
                | ast::Expr::ExpressionWithAlias { .. }
                | ast::Expr::ExpressionSubquery { .. }
                | ast::Expr::SystemVariable { .. }
        )
}

/// The function BigQuery reports as not found for a value that calls one: the outermost.
fn missing_function(value: &ast::Expr) -> Option<(String, Span)> {
    let (function, span) = match value {
        ast::Expr::Parenthesized { inner, .. } => return missing_function(inner),
        ast::Expr::Unary {
            op: ast::UnaryOp::Plus,
            operand,
            ..
        } => return missing_function(operand),
        ast::Expr::FunctionCall {
            name,
            chained_base: None,
            span,
            ..
        } if name.names.len() == 1 => {
            return Some((to_identifier_literal(&name.names[0].name), *span));
        }
        ast::Expr::Unary { op, span, .. } => (unary_operator_function(*op)?, *span),
        ast::Expr::Binary {
            op, right, span, ..
        }
        | ast::Expr::BitwiseShift {
            op,
            right,
            shift_loc: ast::Location { span },
            ..
        } => (binary_operator_function(*op, right)?, *span),
        ast::Expr::And { span, .. } => (BuiltinFunction::InternalAnd, *span),
        ast::Expr::Or { span, .. } => (BuiltinFunction::InternalOr, *span),
        ast::Expr::Concat { span, .. } => (BuiltinFunction::InternalConcatOp, *span),
        ast::Expr::Between { between_loc, .. } => {
            (BuiltinFunction::InternalBetween, between_loc.span)
        }
        ast::Expr::In {
            rhs: ast::PredicateRhs::List(_),
            in_loc,
            ..
        } => (BuiltinFunction::InternalIn, in_loc.span),
        ast::Expr::Case { operand, span, .. } => {
            let function = if operand.is_some() {
                BuiltinFunction::InternalCaseWithValue
            } else {
                BuiltinFunction::InternalCaseNoValue
            };
            (function, *span)
        }
        _ => return None,
    };
    Some((to_identifier_literal(function.name()), span))
}

fn is_literal_value(value: &ast::Expr) -> bool {
    match value {
        ast::Expr::Unary {
            op: ast::UnaryOp::Minus,
            operand,
            ..
        } => matches!(
            **operand,
            ast::Expr::IntLiteral { .. } | ast::Expr::FloatLiteral { .. }
        ),
        _ => matches!(
            value,
            ast::Expr::IntLiteral { .. }
                | ast::Expr::FloatLiteral { .. }
                | ast::Expr::StringLiteral { .. }
                | ast::Expr::BytesLiteral { .. }
                | ast::Expr::BoolLiteral { .. }
                | ast::Expr::NullLiteral { .. }
                | ast::Expr::TypedLiteral { .. }
                | ast::Expr::RangeLiteral { .. }
        ),
    }
}

pub(crate) fn validate_procedure_options(
    statement: &ast::CreateProcedureStatement,
    sql: &str,
    resolved: &r::CreateProcedureStmt,
    catalog: &dyn crate::Catalog,
    options: &crate::AnalyzeOptions,
) -> Result<()> {
    Analyzer::new(
        catalog,
        sql,
        ast::visit::Node::CreateProcedureStatement(statement),
        options,
    )
    .reject_procedure_options(statement, &resolved.code, &mut resolved.option_list.clone())
    .map_err(|error| error.with_source(sql))
}
