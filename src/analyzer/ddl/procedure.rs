use super::function::{DeclarationKind, reject_query_parameter_in_body};
use super::*;
use crate::analyzer::expr::{
    binary_operator_function, quantified_like_function, unary_operator_function,
};
use crate::analyzer::hint_or_option::{OPTION_CLAUSE, option_entries, unknown_option_message};
use crate::bigquery::ddl_option::{self, DdlOption};
use crate::bigquery::object_name::{
    ObjectKind, created_routine_error, qualifier_error, undivided_path_error,
};
use crate::bigquery::option_setting::{
    OptionValues, failed_to_evaluate, not_constant, specified_more_than_once,
};
use crate::bigquery::path::{SESSION_NOT_ALLOWED, is_session_path};
use crate::bigquery::routine_language::{self, SQL, is_spark_language};
use crate::catalog::{
    ConstantEvaluation, ConstantEvaluator, ProcedureBody, checked, evaluated_constant,
};
use crate::script::{
    analysis::check_procedure_body, check_declarations_in_procedure, validate_procedure_body,
};

const STRICT_MODE: &str = "strict_mode";

impl Analyzer<'_> {
    pub(crate) fn resolve_create_procedure(
        &mut self,
        stmt: &ast::CreateProcedureStatement,
    ) -> Result<r::Statement> {
        if let Some(body) = &stmt.body {
            check_declarations_in_procedure(body)?;
        }
        if is_temp(stmt.span, stmt.scope, "CREATE PROCEDURE")? {
            reject!(stmt.span, "CREATE TEMP PROCEDURE is not supported");
        }
        // BigQuery checks a strict procedure before it runs the statement that creates it. The errors
        // of others, and those in the body of another procedure, are of the step.
        let in_step = |error: Error| error.in_a_script_step_at(stmt.span);
        let is_nested = self.analyze_options.in_procedure_body;
        let strict_modes = match self.resolve_strict_modes(stmt) {
            Err(error) if is_nested => return Err(in_step(error)),
            strict_modes => strict_modes?,
        };
        let language = stmt.language.as_ref();
        let is_sql = language.is_none_or(|language| language.name.eq_ignore_case(SQL));
        if let Some(language) = language
            && !is_sql
            && !is_spark_language(&language.name)
        {
            reject!(
                language.span,
                "CREATE PROCEDURE does not support {}",
                language.name
            );
        }
        let in_session = is_session_path(&stmt.name).then(|| SESSION_NOT_ALLOWED.to_owned());
        if is_sql && !is_nested && !strict_mode_is_off(stmt) {
            // No step of a script has these errors: they have neither their position nor their prefix.
            let undivided = || undivided_path_error(ObjectKind::Routine, &stmt.name.name_strs());
            if let Some(message) = in_session.or_else(undivided) {
                return Err(Error::analysis(AnalysisKind::Invalid, message));
            }
            self.resolve_procedure(stmt, strict_modes, true)
        } else {
            invalid_value(in_session)
                .and_then(|()| self.resolve_procedure(stmt, strict_modes, false))
                .map_err(in_step)
        }
    }

    fn resolve_procedure(
        &mut self,
        stmt: &ast::CreateProcedureStatement,
        strict_modes: Vec<Option<r::Expr>>,
        is_checked: bool,
    ) -> Result<r::Statement> {
        let create_mode = create_mode_of!(stmt, "CREATE PROCEDURE")?;
        let arguments: Vec<_> = self
            .resolve_function_parameters(&stmt.parameters, DeclarationKind::Procedure, false)?
            .into_iter()
            .zip(&stmt.parameters.parameters)
            .map(|(argument, parameter)| r::ProcedureSignatureArgument {
                ty: argument.signature_type(),
                name: argument.name,
                mode: parameter.mode,
            })
            .collect();

        if stmt.external_security != ast::SqlSecurity::Unspecified && stmt.body.is_some() {
            reject!(
                stmt.span,
                "EXTERNAL SECURITY clause cannot be used with BEGIN END statement"
            );
        }

        let connection = match &stmt.connection {
            Some(clause) => Some(self.resolve_named_connection(clause)?),
            None => None,
        };

        if let Some(body) = &stmt.body {
            let parameter = body.parameters.first().cloned();
            reject_query_parameter_in_body(parameter, "procedure", &stmt.name.to_sql())?;
            validate_procedure_body(stmt, body)?;
        }

        if let Some(language) = &stmt.language
            && !is_spark_language(&language.name)
        {
            reject!(
                language.span,
                "To write SQL procedure, write the function body using 'BEGIN ... END'"
            );
        }
        if stmt.body.is_some() && connection.is_some() {
            return Err(Error::unsupported(
                "`WITH CONNECTION` on a SQL procedure (BigQuery's response to one that it finds is \
                 not known)",
            ));
        }
        let mut option_list =
            self.resolve_procedure_options(stmt.options.as_ref(), strict_modes, is_checked)?;
        if let Some(body) = &stmt.body
            && is_checked
        {
            let mut parameters = arguments.iter().zip(&stmt.parameters.parameters);
            if let Some((untyped, parameter)) = parameters.find(|(it, _)| it.ty.is_none()) {
                reject!(
                    parameter.span,
                    "ANY TYPE parameter can only be used with procedure having \
                     OPTIONS(strict_mode=false): {}",
                    untyped.name
                );
            }
            let body = ProcedureBody {
                name_path: &stmt.name.name_strs(),
                arguments: &arguments,
                steps: &body.statements,
                sql: self.src,
            };
            match self.catalog.check_procedure_body(&body) {
                Some(result) => checked(result),
                None => check_procedure_body(&body, self.catalog, self.analyze_options),
            }?;
        }
        self.reject_procedure_options(stmt, &mut option_list)?;
        let definition = if let Some(body) = &stmt.body {
            r::ProcedureDefinition::Sql(self.src[body.span.start..body.span.end].to_string())
        } else {
            let language = stmt.language.as_ref();
            let language = language.expect("a procedure has a body or a language");
            let Some(connection) = connection else {
                return Err(Error::analysis(
                    AnalysisKind::InvalidValue,
                    "Connection is required to create a spark procedure",
                ));
            };
            r::ProcedureDefinition::Spark(r::SparkProgram {
                language: language.name.to_string(),
                code: code_of(stmt).to_owned(),
                connection,
                external_security: stmt.external_security,
            })
        };

        Ok(r::Statement::CreateProcedure(r::CreateProcedureStmt {
            name_path: identifier_vector(&stmt.name),
            create_mode,
            arguments,
            option_list,
            definition,
        }))
    }

    /// The value of each option of a procedure that is its `strict_mode`, and `None` for the
    /// others. BigQuery reads it before the rest of the statement.
    fn resolve_strict_modes(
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
    fn resolve_procedure_options(
        &mut self,
        list: Option<&ast::OptionsList>,
        strict_modes: Vec<Option<r::Expr>>,
        is_checked: bool,
    ) -> Result<Vec<r::ResolvedOption>> {
        let entries = option_entries(list);
        entries
            .iter()
            .zip(strict_modes)
            .map(|(entry, strict_mode)| {
                let value = if let Some(value) = strict_mode {
                    value
                } else {
                    if is_checked {
                        reject_call_or_parameter(&entry.value)?;
                    }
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
    /// the name of the procedure's dataset, looks that up, sets the options, checks the procedure's
    /// name, and then the options and the code of a Spark procedure.
    fn reject_procedure_options(
        &self,
        stmt: &ast::CreateProcedureStatement,
        options: &mut [r::ResolvedOption],
    ) -> Result<()> {
        let name = stmt.name.name_strs();
        invalid_value(qualifier_error(ObjectKind::Routine, &name))?;
        checked(self.catalog.check_dataset_of_created(&name))?;
        let values = self
            .set_procedure_options(stmt, options)
            .map_err(|error| error.reclassified_as(AnalysisKind::ScriptStepRestriction))?;
        invalid_value(created_routine_error(&name))?;
        let Some(language) = &stmt.language else {
            return Ok(());
        };
        invalid_value(routine_language::spark_procedure_error(
            &language.name,
            !code_of(stmt).is_empty(),
            &values,
        ))
    }

    /// Reads each option's name and type in written order, then the parameters, sets each option in
    /// written order, rejecting a repeat, a value that is not a constant and a value its option
    /// does not take, and then checks which options are set for the procedure's language, and that the
    /// keys of its `properties` are distinct.
    fn set_procedure_options<'o>(
        &self,
        stmt: &ast::CreateProcedureStatement,
        options: &'o mut [r::ResolvedOption],
    ) -> Result<OptionValues<'o>> {
        let entries = option_entries(stmt.options.as_ref());
        let mut declared_options = Vec::with_capacity(entries.len());
        for (entry, option) in entries.iter().zip(options.iter_mut()) {
            let Some(declared) = ddl_option::lookup(OptionTarget::Procedure, &entry.name.name)
            else {
                reject!(entry.name.span, "{}", unknown_option_message(&entry.name));
            };
            if declared.name != STRICT_MODE {
                option.value = self.coerce_option_value(
                    option.value.clone(),
                    &entry.name,
                    &entry.value,
                    &declared,
                )?;
            }
            declared_options.push(declared);
        }
        reject_unsupported_parameter(stmt)?;
        let mut values = OptionValues::default();
        for (index, (declared, option)) in declared_options.iter().zip(options).enumerate() {
            let mut before = declared_options[..index].iter();
            if before.any(|earlier| earlier.name == declared.name) {
                let message = specified_more_than_once(declared.name, PROCEDURE_OPTIONS);
                reject!(stmt.span, "{message}");
            }
            if option.value.as_literal().is_none() {
                let evaluator = ConstantEvaluator::Statement;
                let problem = not_constant(&option.value, evaluator)
                    .or_else(|| undeclared_parameter_error(&option.value));
                let evaluation = match problem {
                    Some(problem) => ConstantEvaluation::EvaluationError(problem),
                    None => evaluated_constant(self.catalog, &option.value, evaluator)?,
                };
                match evaluation {
                    ConstantEvaluation::Evaluated(value) => option.set_evaluated_value(value),
                    ConstantEvaluation::EvaluationError(problem) => {
                        let failure = failed_to_evaluate(&option.name, PROCEDURE_OPTIONS);
                        reject!(stmt.span, "{problem}; {failure}");
                    }
                    ConstantEvaluation::NotEvaluated => {}
                }
            }
            if let Some(message) = option_value_error(stmt, declared, option)? {
                reject!(stmt.span, "{message}");
            }
            values.push(declared.name, option.value.as_literal().map(Cow::Borrowed));
        }
        let problem = match &stmt.language {
            None => routine_language::spark_option_of_sql_procedure_error(&values),
            Some(language) if !values.is_given(ENGINE) => Some(format!(
                "Missing engine option for language {}",
                language.name.to_upper()
            )),
            Some(_) => values.repeated_key("properties").map(|key| {
                format!("\"property\" Spark Procedure OPTIONS has duplicate key \"{key}\"")
            }),
        };
        match problem {
            Some(problem) => Err(invalid!(stmt.span, "{problem}")),
            None => Ok(values),
        }
    }
}

/// BigQuery's error for evaluating `value`, if that reads a parameter without a value: it names the
/// first of them by name.
fn undeclared_parameter_error(value: &r::Expr) -> Option<String> {
    let nodes = r::visit::Node::Expr(value).descendants();
    let undeclared = nodes.filter_map(|node| match node.as_expr()? {
        r::Expr::Parameter {
            binding: r::ParameterBinding::Name(name),
            declaration,
            ..
        } if *declaration != r::ParameterDeclaration::Declared => Some(name),
        _ => None,
    });
    let name = undeclared.min()?;
    Some(format!("Incomplete query parameters {name}"))
}

fn reject_unsupported_parameter(stmt: &ast::CreateProcedureStatement) -> Result<()> {
    use ast::{FunctionParameterType as P, TemplatedTypeKind as K};
    for parameter in &stmt.parameters.parameters {
        match &parameter.ty {
            P::Simple(_) => {}
            P::Templated(ty) if ty.kind == K::AnyType => {}
            P::Templated(ty) if ty.kind == K::AnyString => reject!(
                stmt.span,
                "ANY STRING argument type is not supported for SQL functions"
            ),
            P::Templated(_) | P::Table(_) => {
                let name = parameter.name.as_ref();
                let name = name.expect("resolution requires the name of every parameter");
                reject!(
                    stmt.span,
                    "Argument '{}' has an unsupported type",
                    name.name
                );
            }
        }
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

/// BigQuery's error for the value of `option`, which is a constant. A SQL procedure's lower-case
/// `strict_mode` is a literal the resolver has already checked.
fn option_value_error(
    stmt: &ast::CreateProcedureStatement,
    declared: &DdlOption,
    option: &r::ResolvedOption,
) -> Result<Option<String>> {
    let name = &option.name;
    if stmt.body.is_some() && name == STRICT_MODE {
        return Ok(None);
    }
    match option.value.as_literal() {
        None if [STRICT_MODE, ENGINE].contains(&declared.name) => Err(Error::unsupported(
            "a procedure's strict_mode or engine option set to a value other than a literal, which \
             BigQuery checks once evaluated",
        )),
        None => Ok(None),
        Some(r::Value::Null) => Ok(routine_language::null_procedure_option_error(name)),
        Some(value) => Ok(declared.value_error(value, name, PROCEDURE_OPTIONS)),
    }
}

/// The code after `AS`; empty without one.
fn code_of(stmt: &ast::CreateProcedureStatement) -> &str {
    let code = stmt.code.as_ref();
    code.map_or("", ast::Expr::string_literal_text)
}

/// What the first lower-case `strict_mode` of a procedure is set to.
fn strict_mode(stmt: &ast::CreateProcedureStatement) -> Option<&ast::Expr> {
    let mut entries = option_entries(stmt.options.as_ref()).iter();
    let entry = entries.find(|entry| entry.name.as_str() == STRICT_MODE)?;
    Some(entry.value.unparenthesized())
}

/// Whether BigQuery does not check the procedure's statements when it is created.
fn strict_mode_is_off(stmt: &ast::CreateProcedureStatement) -> bool {
    matches!(
        strict_mode(stmt),
        Some(ast::Expr::BoolLiteral { value: false, .. })
    )
}

/// The error of a SQL procedure whose first lower-case `strict_mode` is not written as `TRUE` or
/// `FALSE`.
fn strict_mode_that_is_no_literal(stmt: &ast::CreateProcedureStatement) -> Option<Error> {
    stmt.body.as_ref()?;
    let written = strict_mode(stmt)?;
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

/// Rejects a value that calls a function or reads a parameter, neither of which BigQuery resolves
/// in the options of a procedure that it checks.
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
        E::FunctionCall(ast::FunctionCall {
            chained_base: Some(operand),
            ..
        }) => reject_call_or_parameter(operand)?,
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
        }
        | E::IntLiteral { .. }
        | E::FloatLiteral { .. }
        | E::StringLiteral { .. }
        | E::BytesLiteral { .. }
        | E::BoolLiteral { .. }
        | E::NullLiteral { .. }
        | E::TypedLiteral { .. }
        | E::RangeLiteral { .. } => true,
        E::Unary {
            op: ast::UnaryOp::Minus,
            operand,
            ..
        } => matches!(**operand, E::IntLiteral { .. } | E::FloatLiteral { .. }),
        E::IntervalExpr { value, .. } => matches!(**value, E::StringLiteral { .. }),
        _ => false,
    }
}

/// The function that BigQuery looks for where `expr` calls one or applies an operator.
fn missing_function(expr: &ast::Expr) -> Option<(String, Span)> {
    use BuiltinFunction as B;
    use ast::Expr as E;
    let (function, span) = match expr {
        E::FunctionCall(ast::FunctionCall { name, args, .. }) => {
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
        E::Case { operand, span, .. } => match operand {
            Some(_) => (B::InternalCaseWithValue, *span),
            None => (B::InternalCaseNoValue, *span),
        },
        E::Extract { span, .. } => (B::InternalExtract, *span),
        E::IntervalExpr { span, .. } => (B::InternalInterval, *span),
        _ => return None,
    };
    Some((to_identifier_literal(function.name()), span))
}
