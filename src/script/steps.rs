//! What the steps of a script do with its variables, and how far a check of a script goes.

use super::check_nested_lists;
use super::dynamic::dynamic_statement;
use super::variables::{Variable, Variables};
use crate::analyzer::types::resolve_variable_type;
use crate::ascii::repeated_name;
use crate::ast::{self, StatementKind as S};
use crate::bigquery::nesting_depth::variable_type_error;
use crate::bigquery::statement_check::{StatementCheck, statement_check};
use crate::catalog::{ProcedureBody, path_segments};
use crate::error::{Error, Span};
use crate::resolved::Value;
use crate::types::{StructField, Type};

/// Finds the types and values of the expressions in a script, by analysis or by a run.
pub trait StepEvaluator {
    /// Why a step fails: for an expression or a statement in it, or for what it does with them.
    type Error: From<Error>;

    /// The variables that the next expression or statement can read.
    fn variables(&mut self) -> &mut Variables;

    /// The type of `expression`, coerced to `target`, and its value unless only a run knows it.
    fn expression(
        &mut self,
        expression: &ast::Expr,
        target: Option<&Type>,
    ) -> Result<(Type, Option<Value>), Self::Error>;
}

/// What analyzes the statements of a script for [`analyze_steps`].
pub trait StepAnalyzer: StepEvaluator {
    /// What a dry run tells of a statement.
    type Answer;

    /// Analyzes a statement of its own, a `CALL` or a `SET` of a system variable. `answer` is what
    /// the script returns unless a later statement replaces it.
    fn statement(
        &mut self,
        statement: &ast::Statement,
        answer: &mut Option<Self::Answer>,
    ) -> Result<(), Self::Error>;

    /// Is called if the check leaves out steps, for which BigQuery calls the bytes a `LOWER_BOUND`.
    fn ends_early(&mut self) {}
}

/// Where the steps are that [`analyze_steps`] goes through.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct StepContext {
    /// Whether they are the body of a procedure created in strict mode.
    pub is_procedure_body: bool,
    /// Whether they run in a session, where `DROP FUNCTION` may name a function that stays.
    pub in_session: bool,
    /// Whether they run in a transaction that the session has begun.
    pub in_transaction: bool,
}

/// Runs a `DECLARE` or a `SET`. Any other statement does nothing.
pub fn assign_variables<E: StepEvaluator>(
    statement: &ast::Statement,
    sql: &str,
    evaluator: &mut E,
) -> Result<(), E::Error> {
    match &statement.kind {
        S::VariableDeclaration(declaration) => {
            let ty = declaration.ty.as_ref();
            let written = ty.map(|ty| resolve_variable_type(ty, sql)).transpose()?;
            let (declared, type_parameters) =
                written.map_or_default(|ty| (Some(ty.ty), ty.type_parameters));
            let default = declaration.default.as_ref();
            let (ty, value) = match default {
                Some(default) => evaluator.expression(default, declared.as_ref())?,
                None => (
                    declared.clone().expect("a type or a default is written"),
                    Some(Value::Null),
                ),
            };
            let at = default.map_or(statement.span, ast::Expr::span);
            if declared.is_none() {
                check_type(&ty, at)?;
            }
            for name in &declaration.names {
                evaluator.variables().declare(Variable {
                    type_parameters: type_parameters.clone(),
                    ..Variable::new(&*name.name, ty.clone())
                });
                assign(name, value.clone(), at, evaluator.variables())?;
            }
        }
        S::SingleAssignment(set) => {
            let ty = type_of(&set.variable, evaluator.variables())?;
            let (_, value) = evaluator.expression(&set.value, Some(&ty))?;
            assign(
                &set.variable,
                value,
                set.value.span(),
                evaluator.variables(),
            )?;
        }
        S::AssignmentFromStruct(set) => {
            let row = row_of(&set.variables, evaluator.variables())?;
            let (_, value) = evaluator.expression(&set.value, Some(&row))?;
            let mut fields = match value {
                Some(Value::Struct(fields)) => fields.into_iter().map(Some).collect(),
                value => vec![value; set.variables.len()],
            }
            .into_iter();
            for (index, variable) in set.variables.iter().enumerate() {
                let value = fields.next().expect("a value for each variable");
                assign(
                    variable,
                    value,
                    field_span(&set.value, index),
                    evaluator.variables(),
                )?;
            }
        }
        _ => {}
    }
    Ok(())
}

fn assign(
    variable: &ast::Identifier,
    value: Option<Value>,
    at: Span,
    variables: &mut Variables,
) -> crate::Result<()> {
    let assigned = variables.assign(&variable.name, value);
    assigned.map_err(|message| invalid!(at, "{message}"))
}

pub(super) fn type_of(name: &ast::Identifier, variables: &Variables) -> crate::Result<Type> {
    match variables.find(&name.name) {
        Some(variable) => Ok(variable.ty.clone()),
        None => Err(invalid!(name.span, "Undeclared variable: {}", name.name)),
    }
}

/// The type of the row that `SET (name, ...)` assigns.
fn row_of(names: &[ast::Identifier], variables: &Variables) -> crate::Result<Type> {
    if let Some(name) = repeated_name(names) {
        reject!(
            name.span,
            "Assigning multiple values to variable: {}",
            name.name
        );
    }
    let types = names.iter().map(|name| type_of(name, variables));
    let fields = types.map(|ty| ty.map(StructField::unnamed));
    Ok(Type::Struct(
        fields.collect::<crate::Result<Vec<_>>>()?.into(),
    ))
}

/// Where the field `index` of the row `value` is written, or else the row.
fn field_span(value: &ast::Expr, index: usize) -> Span {
    let value = value.unparenthesized();
    let field = match value {
        ast::Expr::StructConstructorWithParens { fields, .. } => fields.get(index),
        ast::Expr::StructConstructorWithKeyword { args, .. } => args.get(index).map(|it| &it.expr),
        _ => None,
    };
    field.unwrap_or(value).span()
}

/// Refuses a type that nests too deeply for a variable.
pub(super) fn check_type(ty: &Type, at: Span) -> crate::Result<()> {
    variable_type_error(ty).map_or(Ok(()), |message| Err(invalid!(at, "{message}")))
}

/// Analyzes the steps of a [valid](super::validate) script as BigQuery's dry run does. Returns what
/// `analyzer` tells of the statement whose result they return, if no step is left out.
pub fn analyze_steps<A: StepAnalyzer>(
    steps: &ast::StatementList,
    sql: &str,
    context: StepContext,
    analyzer: &mut A,
) -> Result<Option<A::Answer>, A::Error> {
    let mut check = Check {
        sql,
        context,
        analyzer,
        answer: None,
        ends_at_next_step: false,
        has_ended: false,
    };
    check.steps(steps)?;
    Ok(check.answer)
}

/// Analyzes the body of a procedure in strict mode, with its parameters as variables.
pub fn analyze_procedure_body<A: StepAnalyzer>(
    body: &ProcedureBody<'_>,
    analyzer: &mut A,
) -> Result<(), A::Error> {
    for argument in body.arguments {
        let ty = argument.ty.as_ref().expect("a strict procedure has types");
        if let Some(message) = variable_type_error(ty) {
            return Err(invalid!("{message}").into());
        }
        analyzer.variables().declare(Variable {
            value: Some(Value::Null),
            ..Variable::new(&*argument.name, ty.clone())
        });
    }
    let context = StepContext {
        is_procedure_body: true,
        ..StepContext::default()
    };
    analyze_steps(body.steps, body.sql, context, analyzer).map(drop)
}

struct Check<'a, A: StepAnalyzer> {
    sql: &'a str,
    context: StepContext,
    analyzer: &'a mut A,
    answer: Option<A::Answer>,
    /// Whether a statement ended the check, which leaves any later step unchecked.
    ends_at_next_step: bool,
    /// Whether the check is over, so that the later steps only tell whether `answer` is the last.
    has_ended: bool,
}

impl<A: StepAnalyzer> Check<'_, A> {
    /// Returns whether a step after these can run.
    fn steps(&mut self, steps: &ast::StatementList) -> Result<bool, A::Error> {
        for step in steps {
            if self.ends_at_next_step {
                self.end_early();
            }
            if !self.step(step)? {
                return Ok(false);
            }
        }
        Ok(true)
    }

    fn end_early(&mut self) {
        self.has_ended = true;
        self.analyzer.ends_early();
    }

    fn step(&mut self, step: &ast::Statement) -> Result<bool, A::Error> {
        if self.has_ended {
            if can_answer(step) {
                self.answer = None;
            }
            return Ok(!matches!(step.kind, S::Return(_) | S::Raise(_)));
        }
        match &step.kind {
            S::VariableDeclaration(_) | S::SingleAssignment(_) | S::AssignmentFromStruct(_) => {
                assign_variables(step, self.sql, self.analyzer)?;
                Ok(true)
            }
            S::BeginEndBlock(block) => {
                let around = self.analyzer.variables().len();
                let goes_on = self.steps(&block.statements)?;
                self.analyzer.variables().truncate(around);
                if block.handlers.is_some() && can_answer(step) {
                    self.answer = None;
                }
                Ok(goes_on)
            }
            S::Raise(raise) => {
                if let Some(message) = &raise.message {
                    (self.analyzer).expression(message, Some(&Type::String))?;
                }
                Ok(false)
            }
            S::Return(_) => Ok(false),
            S::ExecuteImmediate(execute) => {
                dynamic_statement(execute, Some(self.context), self.analyzer)?;
                self.answer = None;
                self.ends_at_next_step = true;
                Ok(true)
            }
            S::Call(_) => {
                (self.analyzer).statement(step, &mut self.answer)?;
                self.answer = None;
                self.ends_at_next_step = true;
                Ok(true)
            }
            S::SystemVariableAssignment(_) => {
                (self.analyzer).statement(step, &mut self.answer)?;
                self.answer = None;
                self.end_early();
                Ok(true)
            }
            _ => {
                let check = if drops_temporary_function(step, self.context.in_session) {
                    StatementCheck::Continue
                } else {
                    statement_check(step)
                };
                if check == StatementCheck::Skip {
                    self.end_early();
                    return self.step(step);
                }
                self.ends_at_next_step = check == StatementCheck::Stop;
                self.follow_transaction(step)?;
                (self.analyzer).statement(step, &mut self.answer)?;
                Ok(true)
            }
        }
    }

    /// Refuses a statement that begins a transaction inside another, or ends one that is not there.
    fn follow_transaction(&mut self, step: &ast::Statement) -> Result<(), A::Error> {
        let (begins, refusal) = match &step.kind {
            S::Begin(_) => (
                true,
                "Cannot begin a nested transaction in an active transaction",
            ),
            S::Commit(_) => (false, "There is no active transaction to commit"),
            S::Rollback(_) => (false, "There is no active transaction to rollback"),
            _ => return Ok(()),
        };
        if begins == self.context.in_transaction {
            return Err(invalid!(step.span, "{refusal}").into());
        }
        self.context.in_transaction = begins;
        Ok(())
    }
}

/// Whether `step` can run a statement that has an answer, if an empty one.
fn can_answer(step: &ast::Statement) -> bool {
    match &step.kind {
        S::VariableDeclaration(_)
        | S::SingleAssignment(_)
        | S::AssignmentFromStruct(_)
        | S::Jump(_)
        | S::Raise(_)
        | S::Return(_) => false,
        S::BeginEndBlock(_) | S::If(_) | S::Case(_) | S::While(_) | S::Repeat(_) | S::ForIn(_) => {
            let none_can = |list: &ast::StatementList| !list.iter().any(can_answer);
            check_nested_lists(step, &mut |list| none_can(list).then_some(()).ok_or(())).is_err()
        }
        _ => true,
    }
}

/// Whether `statement` drops a temporary function, as a `DROP FUNCTION` without a dataset does
/// outside of a session.
pub fn drops_temporary_function(statement: &ast::Statement, in_session: bool) -> bool {
    matches!(&statement.kind, S::Drop(drop)
        if !in_session
            && drop.object_kind == ast::SchemaObjectKind::Function
            && path_segments(&drop.name.name_strs()).len() == 1)
}

/// Runs a statement that [`drops_temporary_function`]; `remove` says whether there was one.
pub fn remove_temporary_function(
    statement: &ast::Statement,
    sql: &str,
    remove: impl FnOnce(&str) -> bool,
) -> crate::Result<()> {
    let S::Drop(drop) = &statement.kind else {
        return Ok(());
    };
    let mut written = drop.name.to_sql();
    // BigQuery finds no function by a signature, not even by its own.
    if let Some(signature) = &drop.parameters {
        if drop.is_if_exists {
            reject!(
                statement.span,
                "DROP FUNCTION with signature does not support IF EXISTS"
            );
        }
        written += signature.span.text(sql);
    } else if remove(path_segments(&drop.name.name_strs())[0]) || drop.is_if_exists {
        return Ok(());
    }
    Err(invalid!(drop.name.span, "Not found: Function {written}"))
}
