#![allow(
    missing_docs,
    reason = "fields and variants are named after GoogleSQL's parse tree"
)]

use super::dump::{Dump, Dumper, node};
use super::{Expr, Identifier, Label, Query, StatementList};

node! {
    /// A script block, `[label:] BEGIN ... [EXCEPTION WHEN ERROR THEN ...] END [label]`.
    BeginEndBlock { ?label: Label, !statements: StatementList, ?handlers: ExceptionHandlerList },
    /// The `EXCEPTION` part of a script block.
    ExceptionHandlerList { !handler: ExceptionHandler },
    /// `WHEN ERROR THEN statements`.
    ExceptionHandler { !statements: StatementList },
    /// `IF condition THEN ... [ELSEIF ...] [ELSE ...] END IF`.
    IfStatement {
        !condition: Expr, !then_list: StatementList, ?elseif_clauses: ElseifClauseList,
        ?else_list: StatementList,
    },
    /// The `ELSEIF` clauses of an `IF` statement.
    ElseifClauseList { ..clauses: ElseifClause },
    /// `ELSEIF condition THEN statements`.
    ElseifClause { !condition: Expr, !statements: StatementList },
    /// `CASE [expr] WHEN ... THEN ... [ELSE ...] END CASE`.
    CaseStatement { ?expr: Expr, !when_then: WhenThenClauseList, ?else_list: StatementList },
    /// The `WHEN` clauses of a `CASE` statement.
    WhenThenClauseList { ..clauses: WhenThenClause },
    /// `WHEN condition THEN statements`.
    WhenThenClause { !condition: Expr, !statements: StatementList },
    /// `WHILE condition DO ... END WHILE`, or `LOOP ... END LOOP` when `condition` is `None`.
    WhileStatement { ?label: Label, ?condition: Expr, !statements: StatementList },
    /// `REPEAT ... UNTIL condition END REPEAT`.
    RepeatStatement { ?label: Label, !statements: StatementList, !until: UntilClause },
    /// `UNTIL condition`.
    UntilClause { !condition: Expr },
    /// `FOR variable IN (query) DO ... END FOR`.
    ForInStatement {
        ?label: Label, !variable: Identifier, !query: Box<Query>, !statements: StatementList,
    },
}
