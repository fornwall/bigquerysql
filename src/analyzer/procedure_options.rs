use super::Analyzer;
use super::expr::{binary_operator_function, quantified_like_function, unary_operator_function};
use super::hint_or_option::{OPTION_CLAUSE, option_entries, unknown_option_message};
use crate::ascii::{AsciiCase as _, NameSet};
use crate::ast;
use crate::bigquery::ddl_option::{self, OptionTarget};
use crate::bigquery::object_name::{ObjectKind, created_routine_error, qualifier_error};
use crate::bigquery::option_setting::{
    NOT_A_CONSTANT_EXPRESSION, failed_to_evaluate, specified_more_than_once,
};
use crate::bigquery::routine_language;
use crate::catalog::checked;
use crate::error::{AnalysisKind, Error, Result, Span};
use crate::function::BuiltinFunction;
use crate::lexer::keyword::to_identifier_literal;
use crate::resolved as r;

const STRICT_MODE: &str = "strict_mode";

impl Analyzer<'_> {
    /// The value of each option of a procedure that is its `strict_mode`, and `None` for the
    /// others. BigQuery reads it before the rest of the statement.
    pub(super) fn resolve_strict_modes(
        &mut self,
        stmt: &ast::CreateProcedureStatement,
    ) -> Result<Vec<Option<r::Expr>>> {
        let mut not_literal = strict_mode_that_is_no_literal(stmt);
        let mut values = Vec::new();
        for entry in option_entries(stmt.options.as_ref()) {
            if !entry.name.name.eq_ignore_case(STRICT_MODE) {
                values.push(None);
                continue;
            }
            let option = ddl_option::lookup(OptionTarget::Procedure, STRICT_MODE)
                .expect("a procedure has strict_mode");
            let (value, _) = self.set_option(entry, &option)?;
            if entry.name.as_str() == STRICT_MODE
                && let Some(error) = not_literal.take()
            {
                return Err(error);
            }
            if stmt.body.is_some() {
                reject_call_or_parameter(entry.value.unparenthesized())?;
            }
            values.push(Some(value));
        }
        Ok(values)
    }

    /// Resolves a procedure's option values, with those of
    /// [`resolve_strict_modes`](Self::resolve_strict_modes).
    pub(super) fn resolve_procedure_options(
        &mut self,
        list: Option<&ast::OptionsList>,
        strict_modes: Vec<Option<r::Expr>>,
    ) -> Result<Vec<r::ResolvedOption>> {
        let entries = option_entries(list);
        entries
            .iter()
            .zip(strict_modes)
            .map(|(entry, strict_mode)| {
                let value = if let Some(value) = strict_mode {
                    value
                } else {
                    reject_call_or_parameter(&entry.value)?;
                    self.resolve_option_value(&entry.value, OPTION_CLAUSE)?
                };
                Ok(r::ResolvedOption {
                    qualifier: None,
                    name: entry.name.name.to_string(),
                    value,
                    assignment_op: entry.op,
                })
            })
            .collect()
    }

    /// Rejects `stmt`'s name and options as BigQuery does once it has checked its body: it checks
    /// the name of the procedure's dataset, looks that up, reads each option's name and type in written
    /// order, then the parameters, sets each option in written order, rejecting a repeat, a value
    /// that is not a constant and a value its option does not take, and then checks the options
    /// against the procedure's language and code, and last the procedure's name.
    pub(super) fn reject_procedure_options(
        &self,
        stmt: &ast::CreateProcedureStatement,
        options: &mut [r::ResolvedOption],
    ) -> Result<()> {
        let reject = |message| {
            let kind = AnalysisKind::ScriptStepRestriction;
            Err(Error::analysis_of(kind, stmt.span, message))
        };
        let name = stmt.name.name_strs();
        invalid_value(qualifier_error(ObjectKind::Routine, &name))?;
        checked(self.catalog.check_dataset_of_created(&name))?;
        let entries = option_entries(stmt.options.as_ref());
        for (entry, option) in entries.iter().zip(options.iter_mut()) {
            let Some(declared) = ddl_option::lookup(OptionTarget::Procedure, &entry.name.name)
            else {
                return Err(Error::analysis_of(
                    AnalysisKind::ScriptStepRestriction,
                    entry.name.span,
                    unknown_option_message(&entry.name),
                ));
            };
            if declared.name == STRICT_MODE {
                continue;
            }
            option.value = self
                .coerce_option_value(option.value.clone(), &entry.name, &entry.value, &declared)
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
            return reject(message);
        }
        let is_set = |name: &str| {
            options
                .iter()
                .any(|option| option.name.eq_ignore_case(name) && !option.value.is_null_literal())
        };
        let Some(language) = &stmt.language else {
            return match routine_language::spark_option_of_sql_procedure_error(is_set) {
                Some(message) => reject(message),
                None => invalid_value(created_routine_error(&name)),
            };
        };
        if !is_set(ENGINE) {
            let language = language.name.to_upper();
            return reject(format!("Missing engine option for language {language}"));
        }
        // `resolve_create_procedure` rejects a connection as unsupported before this check.
        debug_assert!(stmt.connection.is_none());
        let code = stmt.code.as_ref().map(ast::Expr::string_literal_text);
        let has_body = code.is_some_and(|code| !code.is_empty());
        match routine_language::missing_spark_connection_error(&language.name, has_body, is_set) {
            Some(message) => Err(Error::analysis(AnalysisKind::InvalidValue, message)),
            None => Err(Error::unsupported(
                "a Spark procedure whose option values BigQuery checks in ways this analyzer does \
                 not model",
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
        return Err(Error::analysis_of(
            AnalysisKind::ScriptStepRestriction,
            stmt.span,
            message,
        ));
    }
    Ok(())
}

const ENGINE: &str = "engine";

const PROCEDURE_OPTIONS: &str = "procedure OPTIONS";

fn invalid_value(message: Option<String>) -> Result<()> {
    message.map_or(Ok(()), |message| {
        Err(Error::analysis(AnalysisKind::InvalidValue, message))
    })
}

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
    let Some(value) = value.as_literal() else {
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
        value => ddl_option::lookup(OptionTarget::Procedure, name)
            .and_then(|option| option.value_error(value, name, PROCEDURE_OPTIONS)),
    })
}

/// The error of a SQL procedure whose first lower-case `strict_mode` is not written as `TRUE` or
/// `FALSE`.
fn strict_mode_that_is_no_literal(stmt: &ast::CreateProcedureStatement) -> Option<Error> {
    stmt.body.as_ref()?;
    let mut entries = option_entries(stmt.options.as_ref()).iter();
    let written = (entries
        .find(|entry| entry.name.as_str() == STRICT_MODE)?
        .value)
        .unparenthesized();
    let is_literal = matches!(written, ast::Expr::BoolLiteral { .. });
    (!is_literal).then(|| invalid!(written.span(), "strict_mode must be literal true or false"))
}

/// Checks a statement of a script before it is analyzed, as BigQuery does for the `strict_mode` of
/// a procedure. It does not for a request that is one `CREATE PROCEDURE`, with or without temporary
/// functions before it.
pub fn check_script_step(statement: &ast::Statement, sql: &str) -> Result<()> {
    let ast::StatementKind::CreateProcedure(create) = &statement.unhinted().kind else {
        return Ok(());
    };
    strict_mode_that_is_no_literal(create).map_or(Ok(()), |error| Err(error.with_source(sql)))
}

/// Whether a procedure's resolved options set `strict_mode` to `FALSE`, in which case BigQuery does
/// not check the body's statements when the procedure is created. The first of two counts.
pub(super) fn strict_mode_is_off(options: &[r::ResolvedOption]) -> bool {
    let strict_mode = options.iter().find(|option| option.name == STRICT_MODE);
    strict_mode.is_some_and(|option| option.value.as_literal() == Some(&r::Value::Bool(false)))
}

fn reads_subquery(value: &r::Expr) -> bool {
    r::visit::Node::Expr(value)
        .descendants()
        .any(|node| matches!(node.as_expr(), Some(r::Expr::SubqueryExpr(_))))
}

/// Rejects a value that calls a function or reads a parameter, neither of which BigQuery resolves
/// in a procedure's options (dry runs of 2026-12-30).
fn reject_call_or_parameter(value: &ast::Expr) -> Result<()> {
    use ast::Expr as E;
    let mut expressions = ast::visit::Node::Expr(value)
        .descendants()
        .filter_map(ast::visit::Node::as_expr);
    let Some(expr) = expressions.find(|expr| !calls_nothing(expr)) else {
        return Ok(());
    };
    // BigQuery looks for the function of a call before it resolves the arguments, but for these.
    match expr {
        E::FunctionCall {
            chained_base: Some(operand),
            ..
        } => reject_call_or_parameter(operand)?,
        E::Extract { source, .. } => reject_call_or_parameter(source)?,
        E::IntervalExpr { value, .. } => reject_call_or_parameter(value)?,
        _ => {}
    }
    Err(match expr {
        E::NamedParameter { span, .. } | E::PositionalParameter { span, .. } => {
            invalid!(*span, "Parameters are not supported")
        }
        E::AnalyticFunctionCall { span, .. } => {
            invalid!(*span, "Analytic function not allowed in option")
        }
        _ => match missing_function(expr) {
            Some((name, span)) => invalid!(span, "Function not found: {name}"),
            None => Error::unsupported(
                "a procedure option value that calls a function or operator in a shape whose \
                 BigQuery error is not known (BigQuery resolves these values without its function \
                 catalog)",
            ),
        },
    })
}

/// Whether BigQuery resolves `expr` itself, though perhaps not what is in it.
fn calls_nothing(expr: &ast::Expr) -> bool {
    use ast::Expr as E;
    match expr {
        E::Path(_)
        | E::Parenthesized { .. }
        | E::Cast { .. }
        | E::ArrayConstructor { .. }
        | E::StructConstructorWithParens { .. }
        | E::StructConstructorWithKeyword { .. }
        | E::ExpressionWithAlias { .. }
        | E::ExpressionSubquery { .. }
        | E::SystemVariable { .. }
        | E::DotIdentifier { .. }
        | E::WithExpression { .. }
        | E::Unary {
            op: ast::UnaryOp::Plus,
            ..
        }
        | E::In {
            rhs: ast::PredicateRhs::Subquery(_),
            ..
        } => true,
        E::IntervalExpr { value, .. } => matches!(**value, E::StringLiteral { .. }),
        _ => is_literal_value(expr),
    }
}

/// The function that BigQuery looks for where `expr` calls one or applies an operator.
fn missing_function(expr: &ast::Expr) -> Option<(String, Span)> {
    use BuiltinFunction as B;
    use ast::Expr as E;
    let (function, span) = match expr {
        E::FunctionCall { name, args, .. } => {
            let mut names = name.name_strs();
            if let ([name], [E::Star { .. }]) = (&*names, &**args)
                && name.eq_ignore_case("COUNT")
            {
                names = vec![B::InternalCountStar.name()];
            } else if let [prefix, _, ..] = *names
                && prefix.eq_ignore_case("SAFE")
            {
                names.remove(0);
            }
            let names = Vec::from_iter(names.into_iter().map(to_identifier_literal));
            return Some((names.join("."), name.span));
        }
        E::Unary { op, span, .. } => (unary_operator_function(*op)?, *span),
        E::Binary {
            op, right, span, ..
        }
        | E::BitwiseShift {
            op,
            right,
            shift_loc: ast::Location { span },
            ..
        } => (binary_operator_function(*op, right), *span),
        E::And { span, .. } => (B::InternalAnd, *span),
        E::Or { span, .. } => (B::InternalOr, *span),
        E::Concat { span, .. } => (B::InternalConcatOp, *span),
        E::Between { between_loc, .. } => (B::InternalBetween, between_loc.span),
        E::In { rhs, in_loc, .. } => match rhs {
            ast::PredicateRhs::List(_) => (B::InternalIn, in_loc.span),
            ast::PredicateRhs::Unnest(_) => (B::InternalInArray, in_loc.span),
            ast::PredicateRhs::Subquery(_) => return None,
        },
        E::Quantified {
            op: ast::QuantifiedOp::Like { negated },
            op_loc,
            quantifier,
            rhs,
            ..
        } => {
            let is_array = match rhs {
                ast::PredicateRhs::List(_) => false,
                ast::PredicateRhs::Unnest(_) => true,
                ast::PredicateRhs::Subquery(_) => return None,
            };
            let function = quantified_like_function(quantifier.op, *negated, is_array);
            (function, op_loc.span)
        }
        E::Case { operand, span, .. } => {
            let has_operand = operand.is_some();
            let function = if has_operand {
                B::InternalCaseWithValue
            } else {
                B::InternalCaseNoValue
            };
            (function, *span)
        }
        E::Extract { span, .. } => (B::InternalExtract, *span),
        E::IntervalExpr { span, .. } => (B::InternalInterval, *span),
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
