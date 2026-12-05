#![allow(
    missing_docs,
    reason = "fields and variants are named after GoogleSQL's parse tree"
)]

use super::dump::{Dump, Dumper, node};
use super::{
    Alias, Expr, Identifier, IdentifierList, PathExpression, Statement, TvfArgument, Type,
};

node! {
    /// A multi-statement script, as [`parse_script`](crate::parse_script) returns it.
    Script { !statements: StatementList },
    /// The statements of a script or of a block or loop body.
    StatementList { ..statements: Statement },
}

impl std::ops::Deref for StatementList {
    type Target = [Statement];

    fn deref(&self) -> &[Statement] {
        &self.statements
    }
}

impl<'a> IntoIterator for &'a StatementList {
    type Item = &'a Statement;
    type IntoIter = std::slice::Iter<'a, Statement>;

    fn into_iter(self) -> std::slice::Iter<'a, Statement> {
        self.statements.iter()
    }
}

node! {
    /// `label:` before a block or loop, or the label a `BREAK` or `CONTINUE` names.
    Label { !name: Identifier },
    /// `DECLARE name, ... [type] [DEFAULT value]`.
    VariableDeclaration { !names: IdentifierList, ?ty: Type, ?default: Expr },
}

/// The keyword of a [`BreakStatement`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum BreakKeyword {
    /// `BREAK`
    Break,
    /// `LEAVE`
    Leave,
}

impl BreakKeyword {
    /// The keyword as written in upper case.
    pub fn text(self) -> &'static str {
        match self {
            BreakKeyword::Break => "BREAK",
            BreakKeyword::Leave => "LEAVE",
        }
    }
}

/// The keyword of a [`ContinueStatement`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ContinueKeyword {
    /// `CONTINUE`
    Continue,
    /// `ITERATE`
    Iterate,
}

impl ContinueKeyword {
    /// The keyword as written in upper case.
    pub fn text(self) -> &'static str {
        match self {
            ContinueKeyword::Continue => "CONTINUE",
            ContinueKeyword::Iterate => "ITERATE",
        }
    }
}

node! {
    /// `BREAK [label]` or `LEAVE [label]`.
    BreakStatement { -keyword: BreakKeyword, ?label: Label },
    /// `CONTINUE [label]` or `ITERATE [label]`.
    ContinueStatement { -keyword: ContinueKeyword, ?label: Label },
    /// `RETURN`.
    #[derive(Copy)] ReturnStatement { },
    /// `RAISE [USING MESSAGE = message]`.
    RaiseStatement { ?message: Expr },
    /// `ASSERT condition [AS description]`.
    AssertStatement { !expr: Expr, ?description: Expr },
    /// `CALL procedure(argument, ...)`.
    CallStatement { !name: PathExpression, ..args: TvfArgument },
    /// `EXECUTE IMMEDIATE sql [INTO variable, ...] [USING argument, ...]`.
    ExecuteImmediateStatement {
        !sql: Expr, ?into_clause: ExecuteIntoClause, ?using_clause: ExecuteUsingClause,
    },
    /// `INTO variable, ...` of `EXECUTE IMMEDIATE`.
    ExecuteIntoClause { !identifiers: IdentifierList },
    /// `USING argument, ...` of `EXECUTE IMMEDIATE`.
    ExecuteUsingClause { ..args: ExecuteUsingArgument },
    /// One `value [AS name]` argument of `EXECUTE IMMEDIATE ... USING`.
    ExecuteUsingArgument { !expr: Expr, ?alias: Alias },
}
