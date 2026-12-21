use super::node::node;
use super::{Expr, Identifier, Label, Query, StatementList};

node! {
    /// A script block, `[label:] BEGIN ... [EXCEPTION WHEN ERROR THEN ...] END [label]`.
    BeginEndBlock {
        label: Option<Label>, statements: StatementList, handlers: Option<ExceptionHandlerList>,
    },
    /// The `EXCEPTION` part of a script block.
    ExceptionHandlerList { handler: ExceptionHandler },
    /// `WHEN ERROR THEN statements`.
    ExceptionHandler { statements: StatementList },
    /// `IF condition THEN ... [ELSEIF ...] [ELSE ...] END IF`.
    IfStatement {
        condition: Expr, then_list: StatementList, elseif_clauses: Option<ElseifClauseList>,
        else_list: Option<StatementList>,
    },
    /// The `ELSEIF` clauses of an `IF` statement.
    list ElseifClauseList { ElseifClause },
    /// `ELSEIF condition THEN statements`.
    ElseifClause { condition: Expr, statements: StatementList },
    /// `CASE [expr] WHEN ... THEN ... [ELSE ...] END CASE`.
    CaseStatement {
        expr: Option<Expr>, when_then: WhenThenClauseList, else_list: Option<StatementList>,
    },
    /// The `WHEN` clauses of a `CASE` statement.
    list WhenThenClauseList { WhenThenClause },
    /// `WHEN condition THEN statements`.
    WhenThenClause { condition: Expr, statements: StatementList },
    /// `WHILE condition DO ... END WHILE`, or `LOOP ... END LOOP` when `condition` is `None`.
    WhileStatement { label: Option<Label>, condition: Option<Expr>, statements: StatementList },
    /// `REPEAT ... UNTIL condition END REPEAT`.
    RepeatStatement { label: Option<Label>, statements: StatementList, until: UntilClause },
    /// `UNTIL condition`.
    UntilClause { condition: Expr },
    /// `FOR variable IN (query) DO ... END FOR`.
    ForInStatement {
        label: Option<Label>, variable: Identifier, query: Box<Query>, statements: StatementList,
    },
}
