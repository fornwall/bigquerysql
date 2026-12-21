use super::hint_or_option::{
    OPTION_CLAUSE, expected_type_failed_to_set, option_entries, resolved_assignment_op,
    unknown_option_message,
};
use super::{Analyzer, Scope, types};
use crate::ascii::EqIgnoreCase as _;
use crate::ascii::NameSet;
use crate::ast;
use crate::bigquery::ddl_option::{self, OptionTarget};
use crate::bigquery::option_setting::{
    NOT_A_CONSTANT_EXPRESSION, OptionList, failed_to_evaluate, failed_to_set, invalid_option_value,
    specified_more_than_once,
};
use crate::bigquery::routine_language::{self, SparkProcedureWithoutAConnection};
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
            return Err(Error::product_restriction(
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
                    assignment_op: resolved_assignment_op(entry.op),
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
            .resolve_expr_in_clause(OPTION_CLAUSE, value, &Scope::empty())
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
            AnalysisKind::ProductRestriction,
            &|expected, found| expected_type_failed_to_set(expected, found, STRICT_MODE),
        )?;
        if reads_subquery(&resolved) {
            return Err(Error::product_restriction(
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
    /// each option's name and type in written order, then sets each in written order, rejecting
    /// a repeat, a value that is not a constant and a value its option does not take, and then
    /// checks the options against the procedure's language and `code`, its `AS` string.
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
            return match routine_language::a_sql_procedure_sets_a_spark_option(is_set) {
                Some(message) => Err(Error::script_step_restriction(Some(statement), message)),
                None => Ok(()),
            };
        };
        if !is_set(ENGINE) {
            return Err(Error::script_step_restriction(
                Some(statement),
                routine_language::missing_engine_option(&language.name),
            ));
        }
        // `resolve_create_procedure` rejects a connection as unsupported before this check.
        debug_assert!(stmt.connection.is_none());
        match routine_language::spark_procedure_without_a_connection(
            &language.name,
            !code.is_empty(),
            is_set,
        ) {
            SparkProcedureWithoutAConnection::Rejected(message) => {
                Err(Error::invalid_option_value(None, message))
            }
            SparkProcedureWithoutAConnection::Unknown => Err(Error::unsupported(
                "a Spark procedure whose option values BigQuery checks in ways this analyzer \
                 does not model",
            )),
        }
    }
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
        r::Value::Null if routine_language::a_procedure_option_is_not_nullable(name) => {
            Some(routine_language::null_is_not_allowed_for_a_procedure_option(name))
        }
        r::Value::String(engine)
            if name.eq_ignore_case(ENGINE) && !routine_language::names_the_spark_engine(engine) =>
        {
            Some(invalid_option_value(engine, name, OptionList::Procedure))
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
        ) => Error::product_restriction(Some(*span), "Parameters are not supported"),
        Some(_) => match first_missing_function(value) {
            Missing::Function(name, span) => {
                Error::product_restriction(Some(span), format!("Function not found: {name}"))
            }
            Missing::Nothing | Missing::Unknown => Error::unsupported(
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

enum Missing {
    Nothing,
    Function(String, Span),
    Unknown,
}

fn first_missing_function(value: &ast::Expr) -> Missing {
    match value {
        ast::Expr::Parenthesized { inner, .. } => first_missing_function(inner),
        ast::Expr::FunctionCall {
            name,
            chained_base: None,
            span,
            ..
        } if name.names.len() == 1 => {
            Missing::Function(to_identifier_literal(&name.names[0].name), *span)
        }
        ast::Expr::Binary {
            op,
            left,
            right,
            span,
        } => match super::expr::binary_operator_function(*op) {
            Some(function) => {
                operands_then([&**left, &**right].into_iter(), function.name(), *span)
            }
            None => Missing::Unknown,
        },
        ast::Expr::Unary {
            op: ast::UnaryOp::Not,
            operand,
            span,
        } => operands_then(
            std::iter::once(&**operand),
            BuiltinFunction::InternalNot.name(),
            *span,
        ),
        ast::Expr::Concat { operands, span } => operands_then(
            operands.iter(),
            BuiltinFunction::InternalConcatOp.name(),
            *span,
        ),
        _ if is_literal_value(value) => Missing::Nothing,
        _ => Missing::Unknown,
    }
}

fn operands_then<'a>(
    operands: impl Iterator<Item = &'a ast::Expr>,
    operator: &str,
    span: Span,
) -> Missing {
    for operand in operands {
        match first_missing_function(operand) {
            Missing::Nothing => {}
            found => return found,
        }
    }
    Missing::Function(to_identifier_literal(operator), span)
}

fn is_literal_value(value: &ast::Expr) -> bool {
    match value {
        ast::Expr::Unary {
            op: ast::UnaryOp::Minus,
            operand,
            ..
        } => matches!(
            operand.unparenthesized(),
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
