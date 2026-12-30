use super::node::node;
use super::{
    AliasedExpr, Expr, Identifier, IdentifierList, PathExpression, Statement, TvfArgument, Type,
};
use crate::error::Span;
use crate::labelled_enum::labelled_enum;

node! {
    /// A multi-statement script, as [`parse_script`](crate::parse_script) returns it.
    Script {
        statements: StatementList,
        /// The query parameters in the script, those of its
        /// [`NotSupportedStatement`](super::NotSupportedStatement)s included.
        -parameters: Vec<QueryParameter>,
    },
    /// The statements of a script or of a block or loop body.
    list StatementList { Statement },
    /// `label:` before a block or loop, or the label a `BREAK` or `CONTINUE` names.
    Label { name: Identifier },
    /// `DECLARE name, ... [type] [DEFAULT value]`.
    VariableDeclaration { names: IdentifierList, ty: Option<Type>, default: Option<Expr> },
}

/// A query parameter that a [`Script`] names: `@name`, or `?` when `name` is `None`.
#[derive(Debug, Clone)]
#[allow(missing_docs, reason = "described above")]
pub struct QueryParameter {
    pub name: Option<Identifier>,
    pub span: Span,
}

labelled_enum! {
    /// The keyword of a [`JumpStatement`].
    pub enum JumpKeyword {
        /// `BREAK`
        Break => "BREAK",
        /// `LEAVE`
        Leave => "LEAVE",
        /// `CONTINUE`
        Continue => "CONTINUE",
        /// `ITERATE`
        Iterate => "ITERATE",
    }
    pub(crate) fn keyword(self) -> &'static str;
}

impl JumpKeyword {
    /// Whether the statement goes on with the next iteration of a loop, rather than after it.
    pub fn continues(self) -> bool {
        matches!(self, JumpKeyword::Continue | JumpKeyword::Iterate)
    }
}

node! {
    /// `{BREAK | LEAVE | CONTINUE | ITERATE} [label]`.
    JumpStatement { -keyword: JumpKeyword, label: Option<Label> } as if keyword.continues() {
        "ContinueStatement"
    } else {
        "BreakStatement"
    },
    /// `RETURN`.
    ReturnStatement { },
    /// `RAISE [USING MESSAGE = message]`.
    RaiseStatement { message: Option<Expr> },
    /// `ASSERT condition [AS description]`.
    AssertStatement { expr: Expr, description: Option<Expr> },
    /// `CALL procedure(argument, ...)`.
    CallStatement { name: PathExpression, args: Vec<TvfArgument> },
    /// `EXECUTE IMMEDIATE sql [INTO variable, ...] [USING argument, ...]`.
    ExecuteImmediateStatement {
        sql: Expr, into_clause: Option<ExecuteIntoClause>,
        using_clause: Option<ExecuteUsingClause>,
    },
    /// `INTO variable, ...` of `EXECUTE IMMEDIATE`.
    ExecuteIntoClause { identifiers: IdentifierList },
    /// `USING value [AS name], ...` of `EXECUTE IMMEDIATE`.
    ExecuteUsingClause { args: Vec<AliasedExpr> },
}
