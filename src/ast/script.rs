use super::dump::{Dump, Dumper, node};
use super::{
    Alias, Expr, Identifier, IdentifierList, PathExpression, Statement, TvfArgument, Type,
};

node! {
    Script { !statements: StatementList },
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
    Label { !name: Identifier },
    VariableDeclaration { !names: IdentifierList, ?ty: Type, ?default: Expr },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum BreakKeyword {
    Break,
    Leave,
}

impl BreakKeyword {
    pub fn text(self) -> &'static str {
        match self {
            BreakKeyword::Break => "BREAK",
            BreakKeyword::Leave => "LEAVE",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ContinueKeyword {
    Continue,
    Iterate,
}

impl ContinueKeyword {
    pub fn text(self) -> &'static str {
        match self {
            ContinueKeyword::Continue => "CONTINUE",
            ContinueKeyword::Iterate => "ITERATE",
        }
    }
}

node! {
    BreakStatement { -keyword: BreakKeyword, ?label: Label },
    ContinueStatement { -keyword: ContinueKeyword, ?label: Label },
    #[derive(Copy)] ReturnStatement { },
    RaiseStatement { ?message: Expr },
    AssertStatement { !expr: Expr, ?description: Expr },
    CallStatement { !name: PathExpression, ..args: TvfArgument },
    ExecuteImmediateStatement {
        !sql: Expr, ?into_clause: ExecuteIntoClause, ?using_clause: ExecuteUsingClause,
    },
    ExecuteIntoClause { !identifiers: IdentifierList },
    ExecuteUsingClause { ..args: ExecuteUsingArgument },
    ExecuteUsingArgument { !expr: Expr, ?alias: Alias },
}
