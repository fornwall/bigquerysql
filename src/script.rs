use crate::ParsedIn;
use crate::ascii::NameSet;
use crate::ast;
use crate::ast::visit::{Node, Visitable};
use crate::error::{Error, Result, Span};

/// Checks the rules BigQuery applies to a script as a whole before running any of it:
/// block nesting depth, `DECLARE` only at the start of a block and without
/// redeclaration, `RAISE` without a message only inside an exception handler, no mix of
/// named and positional parameters, matching labels, and no statement kind BigQuery
/// does not support.
pub fn validate(script: ParsedIn<'_, ast::Script>) -> Result<()> {
    validate_session(script, &[])
}

/// Like [`validate`], for a script run in a session whose earlier scripts declared the
/// variables `existing_names`, which a plain `DECLARE` may not declare again.
pub fn validate_session<'a>(
    script: ParsedIn<'a, ast::Script>,
    existing_names: &[&'a str],
) -> Result<()> {
    let mut declared = DeclaredVariables {
        session_variables: existing_names.to_vec(),
        ..DeclaredVariables::default()
    };
    check_nesting(&script.node.statements, 1)
        .and_then(|()| {
            check_statement_list(
                &script.node.statements,
                Declarations::AllowedAtTheStart,
                &mut declared,
            )
        })
        .and_then(|()| check_re_raises(&script.node.statements, Handler::None))
        .and_then(|()| check_mixed_parameters(script.node))
        .and_then(|()| check_labels(&script.node.statements, &mut Labels::default()))
        .and_then(|()| check_statement_kinds(&script.node.statements))
        .map_err(|e| e.with_source(script.sql))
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
    if validate(ParsedIn::new(&script, sql)).is_err() {
        return RequestShape::Statement(None);
    }
    let statements: Vec<&ast::Statement> = script.statements.statements.iter().collect();
    match statements.as_slice() {
        [statement] if !is_a_script_step(&statement.kind) => {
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
pub fn defines_a_procedure(sql: &str) -> bool {
    crate::parse_script(sql).is_ok_and(|script| {
        matches!(
            script.statements.statements.as_slice(),
            [statement] if matches!(statement.kind, ast::StatementKind::CreateProcedure(_))
        )
    })
}

fn is_a_script_step(kind: &ast::StatementKind) -> bool {
    match kind {
        ast::StatementKind::Hinted(hinted) => is_a_script_step(&hinted.statement.kind),
        ast::StatementKind::VariableDeclaration(_)
        | ast::StatementKind::SingleAssignment(_)
        | ast::StatementKind::ParameterAssignment(_)
        | ast::StatementKind::SystemVariableAssignment(_)
        | ast::StatementKind::AssignmentFromStruct(_)
        | ast::StatementKind::BeginEndBlock(_)
        | ast::StatementKind::If(_)
        | ast::StatementKind::Case(_)
        | ast::StatementKind::While(_)
        | ast::StatementKind::Repeat(_)
        | ast::StatementKind::ForIn(_)
        | ast::StatementKind::Break(_)
        | ast::StatementKind::Continue(_)
        | ast::StatementKind::Return(_)
        | ast::StatementKind::Raise(_)
        | ast::StatementKind::Call(_)
        | ast::StatementKind::ExecuteImmediate(_)
        | ast::StatementKind::CreateProcedure(_) => true,
        _ => false,
    }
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
            .all(|statement| declares_a_temporary_function(statement));
    (all_declarations && !declares_a_temporary_function(query) && !is_a_script_step(&query.kind))
        .then_some(*query)
}

/// Whether `statement` is `CREATE TEMP FUNCTION`.
pub fn declares_a_temporary_function(statement: &ast::Statement) -> bool {
    matches!(
        &statement.kind,
        ast::StatementKind::CreateFunction(function)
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
pub fn statement_kind_refused_by_dynamic_sql(kind: &ast::StatementKind) -> Option<&'static str> {
    match kind {
        ast::StatementKind::Hinted(hinted) => {
            statement_kind_refused_by_dynamic_sql(&hinted.statement.kind)
        }
        ast::StatementKind::BeginEndBlock(_) => Some("BeginEndBlock"),
        ast::StatementKind::If(_) => Some("IfStatement"),
        ast::StatementKind::Case(_) => Some("CaseStatement"),
        ast::StatementKind::While(_) => Some("WhileStatement"),
        ast::StatementKind::Repeat(_) => Some("RepeatStatement"),
        ast::StatementKind::ForIn(_) => Some("ForInStatement"),
        ast::StatementKind::VariableDeclaration(_) => Some("VariableDeclaration"),
        ast::StatementKind::SingleAssignment(_) => Some("SingleAssignment"),
        ast::StatementKind::AssignmentFromStruct(_) => Some("AssignmentFromStruct"),
        ast::StatementKind::Call(_) => Some("CallStatement"),
        ast::StatementKind::ExecuteImmediate(_) => Some("ExecuteImmediateStatement"),
        ast::StatementKind::Raise(_) => Some("RaiseStatement"),
        ast::StatementKind::Return(_) => Some("ReturnStatement"),
        ast::StatementKind::Query(_)
        | ast::StatementKind::Subpipeline(_)
        | ast::StatementKind::CreateTable(_)
        | ast::StatementKind::CreateExternalTable(_)
        | ast::StatementKind::CreateLiveTable(_)
        | ast::StatementKind::CreatePropertyGraphType(_)
        | ast::StatementKind::CreateSnapshotTable(_)
        | ast::StatementKind::CreateSnapshot(_)
        | ast::StatementKind::CreateFunction(_)
        | ast::StatementKind::CreateTableFunction(_)
        | ast::StatementKind::CreateProcedure(_)
        | ast::StatementKind::CreateView(_)
        | ast::StatementKind::CreateIndex(_)
        | ast::StatementKind::CreateModel(_)
        | ast::StatementKind::CreateSchema(_)
        | ast::StatementKind::CreateExternalSchema(_)
        | ast::StatementKind::CreateDatabase(_)
        | ast::StatementKind::CreateConnection(_)
        | ast::StatementKind::CreateSequence(_)
        | ast::StatementKind::CreateConstant(_)
        | ast::StatementKind::CreatePropertyGraph(_)
        | ast::StatementKind::CreateRowAccessPolicy(_)
        | ast::StatementKind::CreatePrivilegeRestriction(_)
        | ast::StatementKind::CreateEntity(_)
        | ast::StatementKind::Drop(_)
        | ast::StatementKind::DropObject(_)
        | ast::StatementKind::DropRowAccessPolicy(_)
        | ast::StatementKind::DropAllRowAccessPolicies(_)
        | ast::StatementKind::Undrop(_)
        | ast::StatementKind::DropPrivilegeRestriction(_)
        | ast::StatementKind::Grant(_)
        | ast::StatementKind::Revoke(_)
        | ast::StatementKind::DropEntity(_)
        | ast::StatementKind::Alter(_)
        | ast::StatementKind::AlterIndex(_)
        | ast::StatementKind::AlterEntity(_)
        | ast::StatementKind::AlterRowAccessPolicy(_)
        | ast::StatementKind::AlterPrivilegeRestriction(_)
        | ast::StatementKind::AlterAllRowAccessPolicies(_)
        | ast::StatementKind::Insert(_)
        | ast::StatementKind::Delete(_)
        | ast::StatementKind::Update(_)
        | ast::StatementKind::Truncate(_)
        | ast::StatementKind::Merge(_)
        | ast::StatementKind::Begin(_)
        | ast::StatementKind::StartBatch(_)
        | ast::StatementKind::RunBatch(_)
        | ast::StatementKind::AbortBatch(_)
        | ast::StatementKind::SetTransaction(_)
        | ast::StatementKind::ParameterAssignment(_)
        | ast::StatementKind::SystemVariableAssignment(_)
        | ast::StatementKind::Commit(_)
        | ast::StatementKind::Rollback(_)
        | ast::StatementKind::Assert(_)
        | ast::StatementKind::Import(_)
        | ast::StatementKind::Module(_)
        | ast::StatementKind::ExportData(_)
        | ast::StatementKind::ExportModel(_)
        | ast::StatementKind::ExportMetadata(_)
        | ast::StatementKind::Describe(_)
        | ast::StatementKind::Show(_)
        | ast::StatementKind::Rename(_)
        | ast::StatementKind::DefineTable(_)
        | ast::StatementKind::Analyze(_)
        | ast::StatementKind::Explain(_)
        | ast::StatementKind::CloneData(_)
        | ast::StatementKind::LoadData(_)
        | ast::StatementKind::Break(_)
        | ast::StatementKind::Continue(_) => None,
    }
}

pub(crate) fn validate_procedure_body<'a>(
    procedure: &'a ast::CreateProcedureStatement,
    body: &'a ast::Script,
) -> Result<()> {
    let mut declared = DeclaredVariables {
        arguments: argument_names(procedure),
        ..DeclaredVariables::default()
    };
    check_statement_list(&body.statements, Declarations::Forbidden, &mut declared)?;
    if let Some(shadowed) = declared.first_shadowed_argument {
        return Err(Error::duplicate_name(
            Some(shadowed.span),
            format!(
                "Variable '{}' previously declared as an argument",
                shadowed.name
            ),
        ));
    }
    check_re_raises(&body.statements, Handler::None)?;
    check_labels(&body.statements, &mut Labels::default())
}

fn argument_names(procedure: &ast::CreateProcedureStatement) -> Vec<&ast::Identifier> {
    procedure
        .parameters
        .parameters
        .iter()
        .filter_map(|parameter| parameter.name.as_ref())
        .collect()
}

/// Returns the declaration a script found for `variable`, or the `Undeclared variable`
/// error at its position when `declared` is `None`.
pub fn declared_variable<T>(
    variable: ParsedIn<'_, ast::Identifier>,
    declared: Option<T>,
) -> Result<T> {
    declared.ok_or_else(|| {
        Error::name_not_found(
            Some(variable.node.span),
            format!("Undeclared variable: {}", variable.node.name),
        )
        .with_source(variable.sql)
    })
}

/// Refuses a `SET (a, b, ...) = ...` that assigns to a variable more than once,
/// comparing names case-insensitively; spans refer to `script_sql`.
pub fn refuse_repeated_assignment_targets(
    targets: &[ast::Identifier],
    script_sql: &str,
) -> Result<()> {
    refuse_repeated_target(targets, script_sql, |target| {
        format!("Assigning multiple values to variable: {}", target.name)
    })
}

/// Refuses an `EXECUTE IMMEDIATE ... INTO` that names a variable more than once,
/// comparing names case-insensitively; spans refer to `script_sql`.
pub fn refuse_repeated_into_targets(targets: &[ast::Identifier], script_sql: &str) -> Result<()> {
    refuse_repeated_target(targets, script_sql, |_| {
        "EXECUTE IMMEDIATE with INTO clause cannot assign to the same variable multiple times"
            .to_string()
    })
}

fn refuse_repeated_target(
    targets: &[ast::Identifier],
    script_sql: &str,
    sentence: impl FnOnce(&ast::Identifier) -> String,
) -> Result<()> {
    let mut seen = NameSet::default();
    match targets.iter().find(|target| !seen.insert(&target.name)) {
        Some(target) => {
            Err(Error::duplicate_name(Some(target.span), sentence(target)).with_source(script_sql))
        }
        None => Ok(()),
    }
}

/// Refuses an `EXECUTE IMMEDIATE ... USING` list that mixes named and positional
/// arguments or repeats a name; `statement` locates the error for the first, and spans
/// refer to `script_sql`.
pub fn refuse_mixed_using(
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

impl SuppliedParameters<'_> {
    fn positional(self) -> usize {
        match self {
            SuppliedParameters::Positional(count) => count,
            SuppliedParameters::Named(_) => 0,
        }
    }

    fn holds(self, name: &str) -> bool {
        match self {
            SuppliedParameters::Named(names) => {
                names.iter().any(|held| held.eq_ignore_ascii_case(name))
            }
            SuppliedParameters::Positional(_) => false,
        }
    }
}

/// Refuses a statement that uses a positional parameter beyond those supplied, or a
/// named parameter that was not supplied.
pub fn refuse_unsupplied_placeholders(
    statement: ParsedIn<'_, ast::Statement>,
    supplied: SuppliedParameters<'_>,
) -> Result<()> {
    let mut highest_positional = 0u32;
    let mut named: Vec<&str> = Vec::new();
    for node in statement.node.descendants() {
        match node {
            Node::Expr(ast::Expr::PositionalParameter { position, .. }) => {
                highest_positional = highest_positional.max(*position);
            }
            Node::Expr(ast::Expr::NamedParameter { name, .. }) => named.push(&name.name),
            _ => {}
        }
    }
    let held = supplied.positional();
    if highest_positional as usize > held {
        return Err(Error::parameter_not_found(
            Some(statement.node.span),
            format!(
                "Script has {highest_positional} positional parameters but only {held} were \
                 supplied"
            ),
        )
        .with_source(statement.sql));
    }
    for name in named {
        if !supplied.holds(name) {
            return Err(Error::parameter_not_found(
                Some(statement.node.span),
                format!("Unknown named query parameter: {name}"),
            )
            .with_source(statement.sql));
        }
    }
    Ok(())
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Declarations {
    AllowedAtTheStart,
    Forbidden,
}

#[derive(Default)]
struct DeclaredVariables<'a> {
    arguments: Vec<&'a ast::Identifier>,
    variables: Vec<&'a ast::Identifier>,
    first_shadowed_argument: Option<&'a ast::Identifier>,
    session_variables: Vec<&'a str>,
    scope_depth: usize,
}

impl<'a> DeclaredVariables<'a> {
    fn declare(&mut self, name: &'a ast::Identifier, replace_session: bool) -> Result<()> {
        if self.first_shadowed_argument.is_none()
            && self
                .arguments
                .iter()
                .any(|held| held.name.eq_ignore_ascii_case(&name.name))
        {
            self.first_shadowed_argument = Some(name);
        }
        if self
            .variables
            .iter()
            .any(|held| held.name.eq_ignore_ascii_case(&name.name))
            || (!replace_session
                && self
                    .session_variables
                    .iter()
                    .any(|held| held.eq_ignore_ascii_case(&name.name)))
        {
            return Err(Error::duplicate_name(
                Some(name.span),
                format!("Variable '{}' redeclaration", name.name),
            ));
        }
        self.variables.push(name);
        Ok(())
    }

    fn leave_scope_of(&mut self, name: &ast::Identifier) {
        if let Some(at) = self
            .variables
            .iter()
            .rposition(|held| held.name.eq_ignore_ascii_case(&name.name))
        {
            self.variables.remove(at);
        }
    }
}

fn check_statement_list<'a>(
    list: &'a ast::StatementList,
    declarations: Declarations,
    declared: &mut DeclaredVariables<'a>,
) -> Result<()> {
    declared.scope_depth += 1;
    let mut still_at_the_start = declarations == Declarations::AllowedAtTheStart;
    let in_scope_before_this_list = declared.variables.len();
    for statement in list {
        let ast::StatementKind::VariableDeclaration(declaration) = &statement.kind else {
            still_at_the_start = false;
            continue;
        };
        if !still_at_the_start {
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
        check_nested_lists_of(statement, declared)?;
    }
    declared.variables.truncate(in_scope_before_this_list);
    declared.scope_depth -= 1;
    Ok(())
}

fn check_nested_lists_of<'a>(
    statement: &'a ast::Statement,
    declared: &mut DeclaredVariables<'a>,
) -> Result<()> {
    match &statement.kind {
        ast::StatementKind::Hinted(hinted) => check_nested_lists_of(&hinted.statement, declared),
        ast::StatementKind::ForIn(for_in) => {
            declared.declare(&for_in.variable, false)?;
            let body = check_statement_list(&for_in.statements, Declarations::Forbidden, declared);
            declared.leave_scope_of(&for_in.variable);
            body
        }
        ast::StatementKind::CreateProcedure(_) => {
            let enclosing = std::mem::take(declared);
            let body = check_nested_lists_under(statement, declared);
            *declared = enclosing;
            body
        }
        _ => check_nested_lists_under(statement, declared),
    }
}

fn check_nested_lists_under<'a>(
    statement: &'a ast::Statement,
    declared: &mut DeclaredVariables<'a>,
) -> Result<()> {
    for_each_nested_list(statement, |nested, declarations| {
        check_statement_list(nested, declarations, declared)
    })
}

fn check_statement_kinds(list: &ast::StatementList) -> Result<()> {
    for statement in list {
        check_statement_kind(statement)?;
    }
    Ok(())
}

fn check_statement_kind(statement: &ast::Statement) -> Result<()> {
    if let ast::StatementKind::Hinted(hinted) = &statement.kind {
        return check_statement_kind(&hinted.statement);
    }
    if let Some(refusal) =
        crate::product::statement_kind_the_analyzer_lacks(&statement.kind, statement.span)
    {
        return Err(refusal);
    }
    if matches!(statement.kind, ast::StatementKind::CreateProcedure(_)) {
        return Ok(());
    }
    for_each_nested_list(statement, |nested, _| check_statement_kinds(nested))
}

fn for_each_nested_list<'a>(
    statement: &'a ast::Statement,
    mut visit: impl FnMut(&'a ast::StatementList, Declarations) -> Result<()>,
) -> Result<()> {
    match &statement.kind {
        ast::StatementKind::Hinted(hinted) => {
            return for_each_nested_list(&hinted.statement, visit);
        }
        ast::StatementKind::BeginEndBlock(block) => {
            visit(&block.statements, Declarations::AllowedAtTheStart)?;
            if let Some(handlers) = &block.handlers {
                visit(&handlers.handler.statements, Declarations::Forbidden)?;
            }
        }
        ast::StatementKind::If(branches) => {
            visit(&branches.then_list, Declarations::Forbidden)?;
            for clause in branches
                .elseif_clauses
                .iter()
                .flat_map(|list| &list.clauses)
            {
                visit(&clause.statements, Declarations::Forbidden)?;
            }
            if let Some(list) = &branches.else_list {
                visit(list, Declarations::Forbidden)?;
            }
        }
        ast::StatementKind::Case(branches) => {
            for clause in &branches.when_then.clauses {
                visit(&clause.statements, Declarations::Forbidden)?;
            }
            if let Some(list) = &branches.else_list {
                visit(list, Declarations::Forbidden)?;
            }
        }
        ast::StatementKind::While(loop_) => visit(&loop_.statements, Declarations::Forbidden)?,
        ast::StatementKind::Repeat(loop_) => visit(&loop_.statements, Declarations::Forbidden)?,
        ast::StatementKind::ForIn(loop_) => visit(&loop_.statements, Declarations::Forbidden)?,
        ast::StatementKind::CreateProcedure(procedure) => {
            if let Some(body) = &procedure.body {
                visit(&body.statements, Declarations::Forbidden)?;
            }
        }
        ast::StatementKind::AbortBatch(_)
        | ast::StatementKind::Alter(_)
        | ast::StatementKind::AlterAllRowAccessPolicies(_)
        | ast::StatementKind::AlterEntity(_)
        | ast::StatementKind::AlterIndex(_)
        | ast::StatementKind::AlterPrivilegeRestriction(_)
        | ast::StatementKind::AlterRowAccessPolicy(_)
        | ast::StatementKind::Analyze(_)
        | ast::StatementKind::Assert(_)
        | ast::StatementKind::AssignmentFromStruct(_)
        | ast::StatementKind::Begin(_)
        | ast::StatementKind::Break(_)
        | ast::StatementKind::Call(_)
        | ast::StatementKind::CloneData(_)
        | ast::StatementKind::Commit(_)
        | ast::StatementKind::Continue(_)
        | ast::StatementKind::CreateConnection(_)
        | ast::StatementKind::CreateConstant(_)
        | ast::StatementKind::CreateDatabase(_)
        | ast::StatementKind::CreateEntity(_)
        | ast::StatementKind::CreateExternalSchema(_)
        | ast::StatementKind::CreateExternalTable(_)
        | ast::StatementKind::CreateFunction(_)
        | ast::StatementKind::CreateIndex(_)
        | ast::StatementKind::CreateLiveTable(_)
        | ast::StatementKind::CreateModel(_)
        | ast::StatementKind::CreatePrivilegeRestriction(_)
        | ast::StatementKind::CreatePropertyGraph(_)
        | ast::StatementKind::CreatePropertyGraphType(_)
        | ast::StatementKind::CreateRowAccessPolicy(_)
        | ast::StatementKind::CreateSchema(_)
        | ast::StatementKind::CreateSequence(_)
        | ast::StatementKind::CreateSnapshot(_)
        | ast::StatementKind::CreateSnapshotTable(_)
        | ast::StatementKind::CreateTable(_)
        | ast::StatementKind::CreateTableFunction(_)
        | ast::StatementKind::CreateView(_)
        | ast::StatementKind::DefineTable(_)
        | ast::StatementKind::Delete(_)
        | ast::StatementKind::Describe(_)
        | ast::StatementKind::Drop(_)
        | ast::StatementKind::DropAllRowAccessPolicies(_)
        | ast::StatementKind::DropEntity(_)
        | ast::StatementKind::DropObject(_)
        | ast::StatementKind::DropPrivilegeRestriction(_)
        | ast::StatementKind::DropRowAccessPolicy(_)
        | ast::StatementKind::ExecuteImmediate(_)
        | ast::StatementKind::Explain(_)
        | ast::StatementKind::ExportData(_)
        | ast::StatementKind::ExportMetadata(_)
        | ast::StatementKind::ExportModel(_)
        | ast::StatementKind::Grant(_)
        | ast::StatementKind::Import(_)
        | ast::StatementKind::Insert(_)
        | ast::StatementKind::LoadData(_)
        | ast::StatementKind::Merge(_)
        | ast::StatementKind::Module(_)
        | ast::StatementKind::ParameterAssignment(_)
        | ast::StatementKind::Query(_)
        | ast::StatementKind::Raise(_)
        | ast::StatementKind::Rename(_)
        | ast::StatementKind::Return(_)
        | ast::StatementKind::Revoke(_)
        | ast::StatementKind::Rollback(_)
        | ast::StatementKind::RunBatch(_)
        | ast::StatementKind::SetTransaction(_)
        | ast::StatementKind::Show(_)
        | ast::StatementKind::SingleAssignment(_)
        | ast::StatementKind::StartBatch(_)
        | ast::StatementKind::Subpipeline(_)
        | ast::StatementKind::SystemVariableAssignment(_)
        | ast::StatementKind::Truncate(_)
        | ast::StatementKind::Undrop(_)
        | ast::StatementKind::Update(_)
        | ast::StatementKind::VariableDeclaration(_) => {}
    }
    Ok(())
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Handler {
    None,
    Enclosing,
}

fn check_re_raises(list: &ast::StatementList, handler: Handler) -> Result<()> {
    for statement in list {
        check_re_raises_of(statement, handler)?;
    }
    Ok(())
}

fn check_re_raises_of(statement: &ast::Statement, handler: Handler) -> Result<()> {
    match &statement.kind {
        ast::StatementKind::Raise(raise) => {
            if raise.message.is_none() && handler == Handler::None {
                return Err(Error::invalid_clause(
                    Some(statement.span),
                    "Cannot re-raise an existing exception outside of an exception handler",
                ));
            }
            Ok(())
        }
        ast::StatementKind::BeginEndBlock(block) => {
            check_re_raises(&block.statements, handler)?;
            match &block.handlers {
                Some(handlers) => check_re_raises(&handlers.handler.statements, Handler::Enclosing),
                None => Ok(()),
            }
        }
        ast::StatementKind::CreateProcedure(_) => Ok(()),
        _ => for_each_nested_list(statement, |nested, _| check_re_raises(nested, handler)),
    }
}

const MAX_NESTING: usize = 50;

fn check_nesting(list: &ast::StatementList, depth: usize) -> Result<()> {
    for statement in list {
        if depth > MAX_NESTING && is_scripting_statement(&statement.kind) {
            return Err(Error::resource_exhausted(
                Some(statement.span),
                format!(
                    "Script statement nesting level exceeds maximum supported limit of \
                     {MAX_NESTING}"
                ),
            ));
        }
        let nested_depth = match statement.kind {
            ast::StatementKind::CreateProcedure(_) => depth,
            _ => depth + 1,
        };
        for_each_nested_list(statement, |nested, _| check_nesting(nested, nested_depth))?;
    }
    Ok(())
}

fn is_scripting_statement(kind: &ast::StatementKind) -> bool {
    match kind {
        ast::StatementKind::Hinted(hinted) => is_scripting_statement(&hinted.statement.kind),
        ast::StatementKind::Break(_) | ast::StatementKind::Continue(_) => true,
        ast::StatementKind::Call(_) | ast::StatementKind::ExecuteImmediate(_) => false,
        _ => statement_kind_refused_by_dynamic_sql(kind).is_some(),
    }
}

struct EnclosingLabel<'a> {
    name: &'a ast::Identifier,
    is_loop: bool,
}

#[derive(Default)]
struct Labels<'a> {
    enclosing: Vec<EnclosingLabel<'a>>,
    loops: usize,
}

impl<'a> Labels<'a> {
    fn find(&self, name: &ast::Identifier) -> Option<&EnclosingLabel<'a>> {
        self.enclosing
            .iter()
            .rev()
            .find(|held| held.name.name.eq_ignore_ascii_case(&name.name))
    }

    fn in_construct<T>(
        &mut self,
        label: Option<&'a ast::Label>,
        is_loop: bool,
        body: impl FnOnce(&mut Self) -> Result<T>,
    ) -> Result<T> {
        if let Some(label) = label {
            if self.find(&label.name).is_some() {
                return Err(Error::duplicate_name(
                    Some(label.span),
                    format!("Label {} already exists", label.name.name),
                ));
            }
            self.enclosing.push(EnclosingLabel {
                name: &label.name,
                is_loop,
            });
        }
        self.loops += usize::from(is_loop);
        let outcome = body(self);
        self.loops -= usize::from(is_loop);
        if label.is_some() {
            self.enclosing.pop();
        }
        outcome
    }
}

fn check_labels<'a>(list: &'a ast::StatementList, labels: &mut Labels<'a>) -> Result<()> {
    for statement in list {
        check_labels_of(statement, labels)?;
    }
    Ok(())
}

fn check_labels_of<'a>(statement: &'a ast::Statement, labels: &mut Labels<'a>) -> Result<()> {
    match &statement.kind {
        ast::StatementKind::Break(jump) => {
            return check_jump(
                statement.span,
                jump.keyword.text(),
                jump.label.as_ref(),
                JumpTarget::AnyLabelledConstruct,
                labels,
            );
        }
        ast::StatementKind::Continue(jump) => {
            return check_jump(
                statement.span,
                jump.keyword.text(),
                jump.label.as_ref(),
                JumpTarget::LoopOnly,
                labels,
            );
        }
        ast::StatementKind::BeginEndBlock(block) => {
            return labels.in_construct(block.label.as_ref(), false, |labels| {
                check_labels(&block.statements, labels)?;
                match &block.handlers {
                    Some(handlers) => check_labels(&handlers.handler.statements, labels),
                    None => Ok(()),
                }
            });
        }
        ast::StatementKind::While(loop_) => {
            return check_loop_labels(loop_.label.as_ref(), &loop_.statements, labels);
        }
        ast::StatementKind::Repeat(loop_) => {
            return check_loop_labels(loop_.label.as_ref(), &loop_.statements, labels);
        }
        ast::StatementKind::ForIn(loop_) => {
            return check_loop_labels(loop_.label.as_ref(), &loop_.statements, labels);
        }
        ast::StatementKind::CreateProcedure(_) => return Ok(()),
        _ => {}
    }
    for_each_nested_list(statement, |nested, _| check_labels(nested, labels))
}

fn check_loop_labels<'a>(
    label: Option<&'a ast::Label>,
    body: &'a ast::StatementList,
    labels: &mut Labels<'a>,
) -> Result<()> {
    labels.in_construct(label, true, |labels| check_labels(body, labels))
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum JumpTarget {
    AnyLabelledConstruct,
    LoopOnly,
}

fn check_jump(
    span: Span,
    keyword: &str,
    label: Option<&ast::Label>,
    target: JumpTarget,
    labels: &Labels<'_>,
) -> Result<()> {
    let Some(label) = label else {
        if labels.loops > 0 {
            return Ok(());
        }
        let unlabelled = match target {
            JumpTarget::AnyLabelledConstruct => " without label",
            JumpTarget::LoopOnly => "",
        };
        return Err(Error::invalid_clause(
            Some(span),
            format!("{keyword}{unlabelled} is only allowed inside of a loop body"),
        ));
    };
    let Some(found) = labels.find(&label.name) else {
        return Err(Error::name_not_found(
            Some(span),
            format!(
                "Label {} does not exist or is out of scope",
                label.name.name
            ),
        ));
    };
    if target == JumpTarget::LoopOnly && !found.is_loop {
        return Err(Error::invalid_clause(
            Some(span),
            format!("{keyword} with label must refer to a loop"),
        ));
    }
    Ok(())
}
