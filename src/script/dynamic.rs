use super::steps::{StepContext, StepEvaluator, check_type, type_of};
use crate::ascii::NameSet;
use crate::ast;
use crate::error::{ErrorKind, Result, Span};
use crate::resolved::Value;
use crate::types::Type;

/// Evaluates what is written in an `EXECUTE IMMEDIATE`: the SQL text and then the arguments of its
/// `USING` clause. Returns the text and the statement in it.
///
/// `check` is the context of a check of the script, and `None` for a run. A check may not know the
/// text, for which this returns `None`.
pub fn dynamic_statement<E: StepEvaluator>(
    execute: &ast::ExecuteImmediateStatement,
    check: Option<StepContext>,
    evaluator: &mut E,
) -> std::result::Result<Option<(String, ast::Statement)>, E::Error> {
    let into = execute.into_clause.as_ref();
    let into = into.map_or_default(|into| &into.identifiers[..]);
    for target in into {
        type_of(target, evaluator.variables())?;
    }
    let (_, text) = evaluator.expression(&execute.sql, Some(&Type::String))?;
    let text = text.filter(|text| check.is_none() || *text != Value::Null);
    let in_procedure = check.is_some_and(|check| check.is_procedure_body);
    if text.is_none() && in_procedure {
        return Ok(None);
    }
    let using = execute.using_clause.as_ref();
    let using = using.map_or_default(|using| &using.args[..]);
    for (index, argument) in using.iter().enumerate() {
        let (ty, _) = evaluator.expression(&argument.expr, None)?;
        check_type(&ty, argument.expr.span())?;
        if in_procedure {
            check_using(&using[..=index], execute.span)?;
        }
    }
    check_using(using, execute.span)?;
    if let Some(target) = repeated(into) {
        let message =
            "EXECUTE IMMEDIATE with INTO clause cannot assign to the same variable multiple times";
        return Err(invalid!(target.span, "{message}").into());
    }
    let parsed = text.map(|text| parse(text, execute.sql.span()));
    Ok(parsed.transpose()?)
}

/// Parses the text of a dynamic statement, the value of an expression at `at`.
fn parse(text: Value, at: Span) -> Result<(String, ast::Statement)> {
    let empty = || invalid!(at, "Empty EXECUTE IMMEDIATE sql string cannot be executed");
    let Value::String(text) = text else {
        reject!(at, "EXECUTE IMMEDIATE sql string cannot be NULL");
    };
    if text.trim().is_empty() {
        return Err(empty());
    }
    let parsed = crate::parse_script(&text).and_then(|script| {
        super::validate(&script, &text, &[])?;
        Ok(script)
    });
    let mut statements = match parsed {
        Ok(script) => script.statements.items,
        Err(error) => {
            let unsupported = match error.kind() {
                ErrorKind::Unsupported => "unsupported: ",
                _ => "",
            };
            let reason = error.message();
            reject!(
                at,
                "Invalid EXECUTE IMMEDIATE sql string `{text}`, {unsupported}{reason}\n"
            );
        }
    };
    let statement = statements.pop().ok_or_else(empty)?;
    if !statements.is_empty() {
        reject!(
            at,
            "EXECUTE IMMEDIATE sql string must contain exactly one statement"
        );
    }
    if let Some(kind) = super::unsupported_dynamic_statement(&statement.kind) {
        reject!(
            at,
            "SQL created by EXECUTE IMMEDIATE contains unsupported statement type: {kind}"
        );
    }
    Ok((text, statement))
}

/// Refuses arguments of `USING` of which only some are named, or two by the same name.
fn check_using(arguments: &[ast::AliasedExpr], statement: Span) -> Result<()> {
    let names = || {
        arguments
            .iter()
            .filter_map(|it| Some(&it.alias.as_ref()?.name))
    };
    let count = names().count();
    if count != 0 && count != arguments.len() {
        reject!(
            statement,
            "EXECUTE IMMEDIATE USING parameters must be all positional or all named."
        );
    }
    match repeated(names()) {
        Some(name) => Err(invalid!(
            name.span,
            "EXECUTE IMMEDIATE USING parameters must have unique names, found duplicate name: {}",
            name.name
        )),
        None => Ok(()),
    }
}

/// The first of `names` that repeats an earlier one, in any case.
pub(super) fn repeated<'a>(
    names: impl IntoIterator<Item = &'a ast::Identifier>,
) -> Option<&'a ast::Identifier> {
    let mut seen = NameSet::default();
    names.into_iter().find(|name| !seen.insert(&name.name))
}
