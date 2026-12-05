use super::hint_or_option::{
    OPTION_CLAUSE, expected_type_failed_to_set, first_repeated_option, resolved_assignment_op,
    unknown_option_message,
};
use super::{Analyzer, ExprContext, Scope, types};
use crate::ast;
use crate::error::{AnalysisKind, Error, Result, Span};
use crate::lexer::keyword::to_identifier_literal;
use crate::product::ddl_option::{self, OptionSite};
use crate::product::option_setting::{
    NOT_A_CONSTANT_EXPRESSION, SparkOptionOnASqlProcedure, a_spark_option_on_a_sql_procedure,
    failed_to_evaluate, failed_to_set, specified_more_than_once,
};
use crate::resolved as r;
use crate::types::Type;

const STRICT_MODE: &str = "strict_mode";

impl Analyzer<'_> {
    pub(super) fn resolve_procedure_options(
        &mut self,
        list: Option<&ast::OptionsList>,
    ) -> Result<Vec<r::ResolvedOption>> {
        let Some(list) = list else {
            return Ok(Vec::new());
        };
        if let Some(entry) = list
            .entries
            .iter()
            .find(|entry| entry.name.name == STRICT_MODE && !may_be_literal(&entry.value))
        {
            return Err(Error::product_restriction(
                Some(entry.value.span()),
                "strict_mode must be literal true or false",
            ));
        }
        list.entries
            .iter()
            .map(|entry| {
                let value = if entry.name.name.eq_ignore_ascii_case(STRICT_MODE) {
                    self.resolve_strict_mode(&entry.value)?
                } else {
                    self.resolve_procedure_option_value(&entry.value)?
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
        if let Some(refusal) = self
            .a_strict_mode_parameter(value)
            .or_else(|| the_first_call_or_parameter(value))
        {
            return Err(refusal);
        }
        let resolved = self
            .in_context(ExprContext::clause(OPTION_CLAUSE), |analyzer| {
                analyzer.resolve_expr(value, &Scope::empty())
            })
            .map_err(|mut error| {
                if let Error::Analysis { message, .. } = &mut error {
                    message.push_str(&format!("; {}", failed_to_set(STRICT_MODE)));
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
        if reads_a_subquery(&resolved) {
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

    fn a_strict_mode_parameter(&self, value: &ast::Expr) -> Option<Error> {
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
                             refusal is unmeasured",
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

    fn resolve_procedure_option_value(&mut self, value: &ast::Expr) -> Result<r::Expr> {
        if let Some(refusal) = the_first_call_or_parameter(value) {
            return Err(refusal);
        }
        match value {
            ast::Expr::Path(path) if path.names.len() == 1 => {
                self.option_identifier_value(value, path.names[0].name.clone())
            }
            _ => self.in_context(ExprContext::clause(OPTION_CLAUSE), |analyzer| {
                analyzer.resolve_expr(value, &Scope::empty())
            }),
        }
    }

    pub(super) fn refuse_procedure_options(
        &self,
        list: Option<&ast::OptionsList>,
        options: &mut [r::ResolvedOption],
        statement: Span,
        runs_sql: bool,
    ) -> Result<()> {
        let Some(list) = list else {
            return Ok(());
        };
        for (entry, option) in list.entries.iter().zip(options.iter_mut()) {
            let Some(declared) = ddl_option::lookup(OptionSite::Procedure, &entry.name.name) else {
                return Err(Error::script_step_restriction(
                    Some(entry.name.span),
                    unknown_option_message(&entry.name),
                ));
            };
            if declared.name == STRICT_MODE {
                refuse_a_strict_mode_spelled_otherwise(entry, &option.value, statement)?;
                continue;
            }
            option.value = self
                .coerce_option_value(
                    option.value.clone(),
                    &entry.name,
                    &entry.value,
                    declared,
                    OptionSite::Procedure,
                )
                .map_err(as_a_script_step_restriction)?;
            if reads_a_subquery(&option.value) {
                return Err(Error::script_step_restriction(
                    Some(statement),
                    format!(
                        "{NOT_A_CONSTANT_EXPRESSION}; {}",
                        failed_to_evaluate(&entry.name.name, PROCEDURE_OPTIONS)
                    ),
                ));
            }
        }
        if let Some(entry) = first_repeated_option(&list.entries) {
            return Err(Error::script_step_restriction(
                Some(statement),
                specified_more_than_once(&entry.name.name, PROCEDURE_OPTIONS),
            ));
        }
        for (entry, option) in list.entries.iter().zip(options.iter()) {
            let name = entry.name.name.as_str();
            if name.eq_ignore_ascii_case(STRICT_MODE)
                || name.eq_ignore_ascii_case(DESCRIPTION)
                || matches!(
                    option.value,
                    r::Expr::Literal {
                        value: r::Value::Null,
                        ..
                    }
                )
            {
                continue;
            }
            return Err(a_spark_option_refusal(
                name,
                &option.value,
                statement,
                runs_sql,
            ));
        }
        Ok(())
    }
}

const DESCRIPTION: &str = "description";

const PROCEDURE_OPTIONS: &str = "procedure OPTIONS";

fn as_a_script_step_restriction(mut error: Error) -> Error {
    if let Error::Analysis { kind, .. } = &mut error {
        *kind = AnalysisKind::ScriptStepRestriction;
    }
    error
}

fn a_spark_option_refusal(name: &str, value: &r::Expr, statement: Span, runs_sql: bool) -> Error {
    let written = match value {
        r::Expr::Literal {
            value: r::Value::String(written),
            ..
        } if runs_sql => Some(written.as_str()),
        _ => None,
    };
    match a_spark_option_on_a_sql_procedure(name, written) {
        SparkOptionOnASqlProcedure::Refused(refusal) => {
            Error::script_step_restriction(Some(statement), refusal)
        }
        SparkOptionOnASqlProcedure::Unmeasured => Error::unsupported(
            "a Spark procedure option (this emulator runs no Spark procedure, and the service's \
             refusal of most of these options on a SQL procedure is unmeasured)",
        ),
    }
}

fn refuse_a_strict_mode_spelled_otherwise(
    entry: &ast::OptionsEntry,
    value: &r::Expr,
    statement: Span,
) -> Result<()> {
    if entry.name.name == STRICT_MODE {
        return Ok(());
    }
    match value {
        r::Expr::Literal {
            value: r::Value::Bool(_),
            ..
        } => Ok(()),
        r::Expr::Literal {
            value: r::Value::Null,
            ..
        } => Err(Error::script_step_restriction(
            Some(statement),
            format!(
                "NULL is not allowed for {STRICT_MODE}; failed to set '{}' in procedure OPTIONS",
                entry.name.name
            ),
        )),
        _ => Err(Error::unsupported(
            "a strict_mode option spelled other than in lower case whose value is not a literal \
             (BigQuery resolves it without its function catalog)",
        )),
    }
}

fn may_be_literal(value: &ast::Expr) -> bool {
    let value = value.unparenthesized();
    if matches!(value, ast::Expr::NullLiteral { .. }) {
        return false;
    }
    is_a_literal(value)
        || matches!(
            value,
            ast::Expr::Path(_)
                | ast::Expr::NamedParameter { .. }
                | ast::Expr::PositionalParameter { .. }
                | ast::Expr::SystemVariable { .. }
                | ast::Expr::ExpressionSubquery { .. }
        )
}

fn reads_a_subquery(value: &r::Expr) -> bool {
    r::visit::Node::Expr(value)
        .descendants()
        .any(|node| matches!(node.as_expr(), Some(r::Expr::SubqueryExpr(_))))
}

fn the_first_call_or_parameter(value: &ast::Expr) -> Option<Error> {
    for node in ast::visit::Node::Expr(value).descendants() {
        let Some(expr) = node.as_expr() else {
            continue;
        };
        match expr {
            ast::Expr::NamedParameter { span, .. }
            | ast::Expr::PositionalParameter { span, .. } => {
                return Some(Error::product_restriction(
                    Some(*span),
                    "Parameters are not supported",
                ));
            }
            _ if calls_nothing(expr) => {}
            _ => {
                return Some(match the_first_missing_function(value) {
                    Missing::Function(name, span) => Error::product_restriction(
                        Some(span),
                        format!("Function not found: {name}"),
                    ),
                    Missing::Nothing | Missing::Unmodelled => Error::unsupported(
                        "a procedure option value that calls a function or operator in a shape \
                         whose refusal is unmeasured (BigQuery resolves these values without its \
                         function catalog)",
                    ),
                });
            }
        }
    }
    None
}

fn calls_nothing(expr: &ast::Expr) -> bool {
    is_a_literal(expr)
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
    Unmodelled,
}

fn the_first_missing_function(value: &ast::Expr) -> Missing {
    match value {
        ast::Expr::Parenthesized { inner, .. } => the_first_missing_function(inner),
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
            None => Missing::Unmodelled,
        },
        ast::Expr::Unary {
            op: ast::UnaryOp::Not,
            operand,
            span,
        } => operands_then(
            std::iter::once(&**operand),
            crate::BuiltinFunction::InternalNot.name(),
            *span,
        ),
        ast::Expr::Concat { operands, span } => operands_then(
            operands.iter(),
            crate::BuiltinFunction::InternalConcatOp.name(),
            *span,
        ),
        _ if is_a_literal(value) => Missing::Nothing,
        _ => Missing::Unmodelled,
    }
}

fn operands_then<'a>(
    operands: impl Iterator<Item = &'a ast::Expr>,
    operator: &str,
    span: Span,
) -> Missing {
    for operand in operands {
        match the_first_missing_function(operand) {
            Missing::Nothing => {}
            found => return found,
        }
    }
    Missing::Function(to_identifier_literal(operator), span)
}

fn is_a_literal(value: &ast::Expr) -> bool {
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
    statement: crate::ParsedIn<'_, ast::CreateProcedureStatement>,
    resolved: &r::CreateProcedureStmt,
    catalog: &dyn crate::Catalog,
    options: &crate::AnalyzeOptions,
) -> Result<()> {
    Analyzer::new(catalog, statement.sql, options)
        .refuse_procedure_options(
            statement.node.options.as_ref(),
            &mut resolved.option_list.clone(),
            statement.node.span,
            statement.node.body.is_some(),
        )
        .map_err(|error| error.with_source(statement.sql))
}
