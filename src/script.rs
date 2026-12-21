use crate::ascii::{EqIgnoreCase as _, NameSet};
use crate::ast::visit::{Node, Visitable};
use crate::ast::{self, StatementKind as S};
use crate::error::{Error, Result, Span};

/// Checks the rules BigQuery applies to a script as a whole before running any of it:
/// block nesting depth, `DECLARE` only at the start of a block and without
/// redeclaration, `RAISE` without a message only inside an exception handler, no mix of
/// named and positional parameters, matching labels, and no statement kind BigQuery
/// does not support.
pub fn validate(script: &ast::Script, sql: &str) -> Result<()> {
    validate_session(script, sql, &[])
}

/// Like [`validate`], for a script run in a session whose earlier scripts declared the
/// variables `existing_names`, which a plain `DECLARE` may not declare again.
pub fn validate_session<'a>(
    script: &'a ast::Script,
    sql: &str,
    existing_names: &[&'a str],
) -> Result<()> {
    let mut declared = DeclaredVariables {
        session_variables: existing_names,
        ..DeclaredVariables::default()
    };
    check_nesting(&script.statements, 1)
        .and_then(|()| check_declarations(&script.statements, true, &mut declared))
        .and_then(|()| check_re_raises(&script.statements, false))
        .and_then(|()| check_mixed_parameters(script))
        .and_then(|()| check_labels(&script.statements, &mut Labels::default()))
        .and_then(|()| check_statement_kinds(&script.statements))
        .map_err(|e| e.with_source(sql))
}

/// Whether BigQuery runs a query request as a script or as a single statement.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RequestShape {
    /// The request runs as a multi-statement script.
    Script,
    /// The request runs as one statement of this type; `None` if the request does not
    /// parse or validate, or its statement has no reported type.
    Statement(Option<crate::service::StatementType>),
}

/// Classifies a query request's SQL as BigQuery does when reporting its statement
/// type: one statement that is not a script step, or temporary function declarations
/// followed by such a statement, is a statement; anything else that validates is a
/// script.
pub fn request_shape(sql: &str) -> RequestShape {
    let Ok(script) = crate::parse_script(sql) else {
        return RequestShape::Statement(None);
    };
    if validate(&script, sql).is_err() {
        return RequestShape::Statement(None);
    }
    let statements: Vec<&ast::Statement> = script.statements.statements.iter().collect();
    match statements.as_slice() {
        [statement] if !is_a_script_step(statement) => {
            RequestShape::Statement(statement.kind.statement_type())
        }
        _ => match query_behind_temporary_functions(&statements) {
            Some(statement) => RequestShape::Statement(statement.kind.statement_type()),
            None => RequestShape::Script,
        },
    }
}

/// Whether `sql` is one `CREATE PROCEDURE`, which reports as a script and runs
/// none of its body.
pub fn defines_procedure(sql: &str) -> bool {
    crate::parse_script(sql).is_ok_and(|script| {
        matches!(
            script.statements.statements.as_slice(),
            [statement] if matches!(statement.kind, S::CreateProcedure(_))
        )
    })
}

fn is_a_script_step(statement: &ast::Statement) -> bool {
    let kind = &statement.unhinted().kind;
    statement_kind_rejected_by_dynamic_sql(kind).is_some()
        || matches!(
            kind,
            S::ParameterAssignment(_)
                | S::SystemVariableAssignment(_)
                | S::Break(_)
                | S::Continue(_)
                | S::CreateProcedure(_)
        )
}

/// The final statement of `statements` when every statement before it, at least one,
/// declares a temporary function and the final one is neither such a declaration nor a
/// script step; BigQuery runs such a request as that one statement.
pub fn query_behind_temporary_functions<'a>(
    statements: &[&'a ast::Statement],
) -> Option<&'a ast::Statement> {
    let [declarations @ .., query] = statements else {
        return None;
    };
    let all_declarations = !declarations.is_empty()
        && declarations
            .iter()
            .all(|statement| declares_temporary_function(statement));
    (all_declarations && !declares_temporary_function(query) && !is_a_script_step(query))
        .then_some(*query)
}

/// Whether `statement` is `CREATE TEMP FUNCTION`.
pub fn declares_temporary_function(statement: &ast::Statement) -> bool {
    matches!(
        &statement.kind,
        S::CreateFunction(function)
            if function.scope == ast::CreateScope::Temporary
    )
}

fn check_mixed_parameters(script: &ast::Script) -> Result<()> {
    let mut named = false;
    let mut positional = false;
    for node in script.descendants() {
        match node {
            Node::Expr(ast::Expr::NamedParameter { .. }) => named = true,
            Node::Expr(ast::Expr::PositionalParameter { .. }) => positional = true,
            _ => continue,
        }
        if named && positional {
            return Err(Error::parameter_not_allowed(
                Some(Span::new(0, 0)),
                "Cannot mix named and positional parameters in scripts",
            ));
        }
    }
    Ok(())
}

/// The node name BigQuery reports for a statement kind `EXECUTE IMMEDIATE` may not run,
/// such as `IfStatement`; `None` for a kind it runs.
#[must_use]
pub fn statement_kind_rejected_by_dynamic_sql(kind: &ast::StatementKind) -> Option<&'static str> {
    match kind {
        S::Hinted(hinted) => statement_kind_rejected_by_dynamic_sql(&hinted.statement.kind),
        S::BeginEndBlock(_) => Some("BeginEndBlock"),
        S::If(_) => Some("IfStatement"),
        S::Case(_) => Some("CaseStatement"),
        S::While(_) => Some("WhileStatement"),
        S::Repeat(_) => Some("RepeatStatement"),
        S::ForIn(_) => Some("ForInStatement"),
        S::VariableDeclaration(_) => Some("VariableDeclaration"),
        S::SingleAssignment(_) => Some("SingleAssignment"),
        S::AssignmentFromStruct(_) => Some("AssignmentFromStruct"),
        S::Call(_) => Some("CallStatement"),
        S::ExecuteImmediate(_) => Some("ExecuteImmediateStatement"),
        S::Raise(_) => Some("RaiseStatement"),
        S::Return(_) => Some("ReturnStatement"),
        _ => None,
    }
}

pub(crate) fn validate_procedure_body<'a>(
    procedure: &'a ast::CreateProcedureStatement,
    body: &'a ast::Script,
) -> Result<()> {
    let mut declared = DeclaredVariables {
        arguments: procedure
            .parameters
            .parameters
            .iter()
            .filter_map(|parameter| parameter.name.as_ref())
            .collect(),
        ..DeclaredVariables::default()
    };
    check_declarations(&body.statements, false, &mut declared)?;
    if let Some(shadowed) = declared.first_shadowed_argument {
        return Err(Error::duplicate_name(
            Some(shadowed.span),
            format!(
                "Variable '{}' previously declared as an argument",
                shadowed.name
            ),
        ));
    }
    check_re_raises(&body.statements, false)?;
    check_labels(&body.statements, &mut Labels::default())
}

/// Returns the declaration a script found for `variable`, or the `Undeclared variable`
/// error at its position when `declared` is `None`.
pub fn declared_variable<T>(
    variable: &ast::Identifier,
    sql: &str,
    declared: Option<T>,
) -> Result<T> {
    declared.ok_or_else(|| {
        Error::name_not_found(
            Some(variable.span),
            format!("Undeclared variable: {}", variable.name),
        )
        .with_source(sql)
    })
}

/// Rejects a `SET (a, b, ...) = ...` that assigns to a variable more than once,
/// comparing names case-insensitively; spans refer to `script_sql`.
pub fn reject_repeated_assignment_targets(
    targets: &[ast::Identifier],
    script_sql: &str,
) -> Result<()> {
    reject_repeated_target(targets, script_sql, |target| {
        format!("Assigning multiple values to variable: {}", target.name)
    })
}

/// Rejects an `EXECUTE IMMEDIATE ... INTO` that names a variable more than once,
/// comparing names case-insensitively; spans refer to `script_sql`.
pub fn reject_repeated_into_targets(targets: &[ast::Identifier], script_sql: &str) -> Result<()> {
    reject_repeated_target(targets, script_sql, |_| {
        "EXECUTE IMMEDIATE with INTO clause cannot assign to the same variable multiple times"
            .to_string()
    })
}

fn reject_repeated_target(
    targets: &[ast::Identifier],
    script_sql: &str,
    message: impl FnOnce(&ast::Identifier) -> String,
) -> Result<()> {
    let mut seen = NameSet::default();
    match targets.iter().find(|target| !seen.insert(&target.name)) {
        Some(target) => {
            Err(Error::duplicate_name(Some(target.span), message(target)).with_source(script_sql))
        }
        None => Ok(()),
    }
}

/// Rejects an `EXECUTE IMMEDIATE ... USING` list that mixes named and positional
/// arguments or repeats a name; `statement` locates the error for the first, and spans
/// refer to `script_sql`.
pub fn reject_mixed_using(
    arguments: &[ast::ExecuteUsingArgument],
    statement: Span,
    script_sql: &str,
) -> Result<()> {
    let named = arguments
        .iter()
        .filter(|argument| argument.alias.is_some())
        .count();
    if named != 0 && named != arguments.len() {
        return Err(Error::invalid_clause(
            Some(statement),
            "EXECUTE IMMEDIATE USING parameters must be all positional or all named.",
        )
        .with_source(script_sql));
    }
    let mut seen = NameSet::default();
    let repeated = arguments
        .iter()
        .filter_map(|argument| argument.alias.as_ref())
        .find(|alias| !seen.insert(&alias.name.name));
    if let Some(alias) = repeated {
        return Err(Error::duplicate_name(
            Some(alias.name.span),
            format!(
                "EXECUTE IMMEDIATE USING parameters must have unique names, found duplicate \
                 name: {}",
                alias.name.name
            ),
        )
        .with_source(script_sql));
    }
    Ok(())
}

/// The query parameters a dynamic statement is run with.
#[derive(Debug, Clone, Copy)]
pub enum SuppliedParameters<'a> {
    /// This many positional parameters.
    Positional(usize),
    /// Parameters with these names, matched case-insensitively.
    Named(&'a [&'a str]),
}

/// Rejects a statement that uses a positional parameter beyond those supplied, or a
/// named parameter that was not supplied.
pub fn reject_unsupplied_placeholders(
    statement: &ast::Statement,
    sql: &str,
    supplied: SuppliedParameters<'_>,
) -> Result<()> {
    let (supplied_count, supplied_names) = match supplied {
        SuppliedParameters::Positional(count) => (count, &[][..]),
        SuppliedParameters::Named(names) => (0, names),
    };
    let mut highest_position = 0u32;
    let mut unknown_name = None;
    for node in statement.descendants() {
        match node {
            Node::Expr(ast::Expr::PositionalParameter { position, .. }) => {
                highest_position = highest_position.max(*position);
            }
            Node::Expr(ast::Expr::NamedParameter { name, .. })
                if unknown_name.is_none()
                    && !supplied_names.iter().any(|n| n.eq_ignore_case(&name.name)) =>
            {
                unknown_name = Some(&name.name);
            }
            _ => {}
        }
    }
    let message = if highest_position as usize > supplied_count {
        format!(
            "Script has {highest_position} positional parameters but only {supplied_count} were \
             supplied"
        )
    } else if let Some(name) = unknown_name {
        format!("Unknown named query parameter: {name}")
    } else {
        return Ok(());
    };
    Err(Error::parameter_not_found(Some(statement.span), message).with_source(sql))
}

#[derive(Default)]
struct DeclaredVariables<'a> {
    arguments: Vec<&'a ast::Identifier>,
    variables: Vec<&'a ast::Identifier>,
    first_shadowed_argument: Option<&'a ast::Identifier>,
    session_variables: &'a [&'a str],
    scope_depth: usize,
}

impl<'a> DeclaredVariables<'a> {
    fn declare(
        &mut self,
        name: &'a ast::Identifier,
        replaces_session_variable: bool,
    ) -> Result<()> {
        let is_among = |declared: &[&ast::Identifier]| {
            declared
                .iter()
                .any(|other| other.name.eq_ignore_case(&name.name))
        };
        if self.first_shadowed_argument.is_none() && is_among(&self.arguments) {
            self.first_shadowed_argument = Some(name);
        }
        if is_among(&self.variables)
            || (!replaces_session_variable
                && self
                    .session_variables
                    .iter()
                    .any(|variable| variable.eq_ignore_case(&name.name)))
        {
            return Err(Error::duplicate_name(
                Some(name.span),
                format!("Variable '{}' redeclaration", name.name),
            ));
        }
        self.variables.push(name);
        Ok(())
    }
}

fn check_declarations<'a>(
    list: &'a ast::StatementList,
    allowed_at_the_start: bool,
    declared: &mut DeclaredVariables<'a>,
) -> Result<()> {
    declared.scope_depth += 1;
    let mut allowed = allowed_at_the_start;
    let enclosing_variables = declared.variables.len();
    for statement in list {
        let S::VariableDeclaration(declaration) = &statement.kind else {
            allowed = false;
            continue;
        };
        if !allowed {
            return Err(Error::invalid_clause(
                Some(statement.span),
                "Variable declarations are allowed only at the start of a block or script",
            ));
        }
        for name in &declaration.names.names {
            declared.declare(name, declared.scope_depth == 1)?;
        }
    }
    for statement in list {
        let statement = statement.unhinted();
        match &statement.kind {
            S::CreateProcedure(_) => {
                let mut declared = DeclaredVariables::default();
                for body in nested_lists(statement) {
                    check_declarations(body, false, &mut declared)?;
                }
            }
            S::ForIn(for_in) => {
                declared.declare(&for_in.variable, false)?;
                check_declarations(&for_in.statements, false, declared)?;
                declared.variables.pop();
            }
            S::BeginEndBlock(block) => {
                check_declarations(&block.statements, true, declared)?;
                if let Some(handlers) = &block.handlers {
                    check_declarations(&handlers.handler.statements, false, declared)?;
                }
            }
            _ => {
                for nested in nested_lists(statement) {
                    check_declarations(nested, false, declared)?;
                }
            }
        }
    }
    declared.variables.truncate(enclosing_variables);
    declared.scope_depth -= 1;
    Ok(())
}

fn check_statement_kinds(list: &ast::StatementList) -> Result<()> {
    for statement in list {
        let statement = statement.unhinted();
        if let Some(error) = crate::bigquery::unanalyzed_statement_error(statement) {
            return Err(error);
        }
        if matches!(statement.kind, S::CreateProcedure(_)) {
            continue;
        }
        for nested in nested_lists(statement) {
            check_statement_kinds(nested)?;
        }
    }
    Ok(())
}

/// The statement lists directly inside a statement, in source order.
fn nested_lists(statement: &ast::Statement) -> impl Iterator<Item = &ast::StatementList> {
    let (first, elseifs, whens, last) = match &statement.unhinted().kind {
        S::BeginEndBlock(block) => {
            let handler = block.handlers.as_ref().map(|list| &list.handler.statements);
            (Some(&block.statements), &[][..], &[][..], handler)
        }
        S::If(branches) => {
            let elseifs = branches.elseif_clauses.as_ref();
            (
                Some(&branches.then_list),
                elseifs.map_or(&[][..], |list| &list.clauses[..]),
                &[][..],
                branches.else_list.as_ref(),
            )
        }
        S::Case(branches) => (
            None,
            &[][..],
            &branches.when_then.clauses[..],
            branches.else_list.as_ref(),
        ),
        S::While(loop_) => (Some(&loop_.statements), &[][..], &[][..], None),
        S::Repeat(loop_) => (Some(&loop_.statements), &[][..], &[][..], None),
        S::ForIn(loop_) => (Some(&loop_.statements), &[][..], &[][..], None),
        S::CreateProcedure(procedure) => {
            let body = procedure.body.as_ref().map(|body| &body.statements);
            (body, &[][..], &[][..], None)
        }
        _ => (None, &[][..], &[][..], None),
    };
    let elseifs = elseifs.iter().map(|clause| &clause.statements);
    let whens = whens.iter().map(|clause| &clause.statements);
    first.into_iter().chain(elseifs).chain(whens).chain(last)
}

fn check_re_raises(list: &ast::StatementList, in_handler: bool) -> Result<()> {
    for statement in list {
        match &statement.kind {
            S::Raise(raise) if raise.message.is_none() && !in_handler => {
                return Err(Error::invalid_clause(
                    Some(statement.span),
                    "Cannot re-raise an existing exception outside of an exception handler",
                ));
            }
            S::BeginEndBlock(block) => {
                check_re_raises(&block.statements, in_handler)?;
                if let Some(handlers) = &block.handlers {
                    check_re_raises(&handlers.handler.statements, true)?;
                }
            }
            S::CreateProcedure(_) => {}
            _ => {
                for nested in nested_lists(statement) {
                    check_re_raises(nested, in_handler)?;
                }
            }
        }
    }
    Ok(())
}

const MAX_NESTING: usize = 50;

fn check_nesting(list: &ast::StatementList, depth: usize) -> Result<()> {
    for statement in list {
        let kind = &statement.unhinted().kind;
        let is_scripting_statement = match kind {
            S::Break(_) | S::Continue(_) => true,
            S::Call(_) | S::ExecuteImmediate(_) => false,
            _ => statement_kind_rejected_by_dynamic_sql(kind).is_some(),
        };
        if depth > MAX_NESTING && is_scripting_statement {
            return Err(Error::resource_exhausted(
                Some(statement.span),
                format!(
                    "Script statement nesting level exceeds maximum supported limit of \
                     {MAX_NESTING}"
                ),
            ));
        }
        let nested_depth = match statement.kind {
            S::CreateProcedure(_) => depth,
            _ => depth + 1,
        };
        for nested in nested_lists(statement) {
            check_nesting(nested, nested_depth)?;
        }
    }
    Ok(())
}

#[derive(Default)]
struct Labels<'a> {
    /// Each enclosing label and whether it labels a loop.
    enclosing: Vec<(&'a ast::Identifier, bool)>,
    loops: usize,
}

impl Labels<'_> {
    /// Whether the innermost statement labelled `name` is a loop, if there is one.
    fn labels_a_loop(&self, name: &ast::Identifier) -> Option<bool> {
        self.enclosing
            .iter()
            .rev()
            .find(|(label, _)| label.name.eq_ignore_case(&name.name))
            .map(|(_, is_loop)| *is_loop)
    }
}

fn check_labels<'a>(list: &'a ast::StatementList, labels: &mut Labels<'a>) -> Result<()> {
    for statement in list {
        let (label, is_loop) = match &statement.kind {
            S::Break(jump) => {
                check_jump(
                    statement.span,
                    jump.keyword.text(),
                    jump.label.as_ref(),
                    false,
                    labels,
                )?;
                continue;
            }
            S::Continue(jump) => {
                check_jump(
                    statement.span,
                    jump.keyword.text(),
                    jump.label.as_ref(),
                    true,
                    labels,
                )?;
                continue;
            }
            S::CreateProcedure(_) => continue,
            S::BeginEndBlock(block) => (&block.label, false),
            S::While(loop_) => (&loop_.label, true),
            S::Repeat(loop_) => (&loop_.label, true),
            S::ForIn(loop_) => (&loop_.label, true),
            _ => (&None, false),
        };
        if let Some(label) = label {
            if labels.labels_a_loop(&label.name).is_some() {
                return Err(Error::duplicate_name(
                    Some(label.span),
                    format!("Label {} already exists", label.name.name),
                ));
            }
            labels.enclosing.push((&label.name, is_loop));
        }
        labels.loops += usize::from(is_loop);
        for nested in nested_lists(statement) {
            check_labels(nested, labels)?;
        }
        labels.loops -= usize::from(is_loop);
        if label.is_some() {
            labels.enclosing.pop();
        }
    }
    Ok(())
}

fn check_jump(
    span: Span,
    keyword: &str,
    label: Option<&ast::Label>,
    is_continue: bool,
    labels: &Labels<'_>,
) -> Result<()> {
    let Some(label) = label else {
        if labels.loops > 0 {
            return Ok(());
        }
        let unlabelled = if is_continue { "" } else { " without label" };
        return Err(Error::invalid_clause(
            Some(span),
            format!("{keyword}{unlabelled} is only allowed inside of a loop body"),
        ));
    };
    match labels.labels_a_loop(&label.name) {
        None => Err(Error::name_not_found(
            Some(span),
            format!(
                "Label {} does not exist or is out of scope",
                label.name.name
            ),
        )),
        Some(false) if is_continue => Err(Error::invalid_clause(
            Some(span),
            format!("{keyword} with label must refer to a loop"),
        )),
        Some(_) => Ok(()),
    }
}
