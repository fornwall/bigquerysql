use super::dump::{Dump, Dumper, node};
use super::{Expr, Identifier, Label, Query, StatementList};

node! {
    BeginEndBlock { ?label: Label, !statements: StatementList, ?handlers: ExceptionHandlerList },
    ExceptionHandlerList { !handler: ExceptionHandler },
    ExceptionHandler { !statements: StatementList },
    IfStatement {
        !condition: Expr, !then_list: StatementList, ?elseif_clauses: ElseifClauseList,
        ?else_list: StatementList,
    },
    ElseifClauseList { ..clauses: ElseifClause },
    ElseifClause { !condition: Expr, !statements: StatementList },
    CaseStatement { ?expr: Expr, !when_then: WhenThenClauseList, ?else_list: StatementList },
    WhenThenClauseList { ..clauses: WhenThenClause },
    WhenThenClause { !condition: Expr, !statements: StatementList },
    WhileStatement { ?label: Label, ?condition: Expr, !statements: StatementList },
    RepeatStatement { ?label: Label, !statements: StatementList, !until: UntilClause },
    UntilClause { !condition: Expr },
    ForInStatement {
        ?label: Label, !variable: Identifier, !query: Box<Query>, !statements: StatementList,
    },
}
