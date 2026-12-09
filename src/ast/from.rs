use crate::labelled_enum::labelled_enum;
use std::fmt;
use std::hash::{Hash, Hasher};

use super::create::labelled;
use super::dump::{Dump, Dumper, dump_delegating};
use super::node::node;
use super::{
    Alias, Expr, GraphTableQuery, Hint, Identifier, PathExpression, PivotOrUnpivot,
    PostfixTableOperator, Query, Tvf, UnnestExpression, WithOffset,
};
use crate::error::Span;
use crate::spine::{Holes, Spine, SpineHash, SpineNode, spine_variants};

node!(
    /// `FROM table_expression`.
    FromClause { !table: TableExpr }
);

/// A table expression in `FROM`, or the right side of a join.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum TableExpr {
    /// A table name or `UNNEST(...)`, with its alias and modifiers.
    Path(Box<TablePathExpression>),
    /// A table-valued function call.
    Tvf(Box<Tvf>),
    /// `(query) [AS alias]`.
    Subquery(Box<TableSubquery>),
    /// `(join)`.
    ParenthesizedJoin(Box<ParenthesizedJoin>),
    /// Two table expressions joined, including comma joins.
    Join(Box<Join>),
    /// `GRAPH_TABLE(...)`.
    GraphTable(Box<GraphTableQuery>),
    /// `GROUP ROWS`.
    GroupRows(Box<GroupRows>),
    /// The pipe input that `|> JOIN` implicitly joins on the left; it spans the operator.
    PipeJoinLhsPlaceholder(Span),
}

impl TableExpr {
    /// Moves the table expressions this one owns onto `stack`, so that dropping a long
    /// join chain takes no recursion. Each node's fields are spelled out so that a new
    /// field holding a table expression fails to compile here until it is moved too.
    fn detach_children(&mut self, stack: &mut Vec<TableExpr>) {
        fn taken() -> TableExpr {
            TableExpr::PipeJoinLhsPlaceholder(Span { start: 0, end: 0 })
        }
        match self {
            TableExpr::Join(j) => {
                let Join {
                    join_type: _,
                    natural: _,
                    join_hint: _,
                    left,
                    hint: _,
                    right,
                    op_loc: _,
                    condition: _,
                    span: _,
                } = &mut **j;
                stack.push(std::mem::replace(&mut **left, taken()));
                stack.push(std::mem::replace(right, taken()));
            }
            TableExpr::ParenthesizedJoin(p) => {
                let ParenthesizedJoin {
                    join,
                    postfix: _,
                    span: _,
                } = &mut **p;
                stack.push(std::mem::replace(join, taken()));
            }
            TableExpr::Path(p) => {
                let TablePathExpression {
                    base: _,
                    hint: _,
                    alias: _,
                    with_offset: _,
                    for_system_time: _,
                    pivot: _,
                    postfix: _,
                    span: _,
                } = &mut **p;
            }
            TableExpr::Tvf(t) => {
                let Tvf {
                    name: _,
                    args: _,
                    hint: _,
                    alias: _,
                    pivot: _,
                    postfix: _,
                    is_lateral: _,
                    span: _,
                } = &mut **t;
            }
            TableExpr::Subquery(s) => {
                let TableSubquery {
                    query: _,
                    alias: _,
                    pivot: _,
                    postfix: _,
                    is_lateral: _,
                    span: _,
                } = &mut **s;
            }
            TableExpr::GraphTable(g) => {
                let GraphTableQuery {
                    graph: _,
                    body: _,
                    alias: _,
                    postfix: _,
                    span: _,
                } = &mut **g;
            }
            TableExpr::GroupRows(g) => {
                let GroupRows {
                    alias: _,
                    pivot: _,
                    postfix: _,
                    span: _,
                } = &mut **g;
            }
            TableExpr::PipeJoinLhsPlaceholder(_) => {}
        }
    }
}

impl Drop for TableExpr {
    fn drop(&mut self) {
        let mut stack = Vec::new();
        self.detach_children(&mut stack);
        while let Some(mut node) = stack.pop() {
            node.detach_children(&mut stack);
        }
    }
}

spine_variants! {
    enum TableExpr, wrapper Spine, hashed,
    chaining {
        Join: boxed Join {
            join_type: copy,
            natural: copy,
            join_hint: copy,
            left: spine,
            hint: clone,
            right: clone,
            op_loc: copy,
            condition: clone,
            span: copy,
        },
    }
    terminal {
        Path: boxed(value) TablePathExpression {
            base,
            hint,
            alias,
            with_offset,
            for_system_time,
            pivot,
            postfix,
            span,
        },
        Tvf: boxed(value) Tvf {
            name,
            args,
            hint,
            alias,
            pivot,
            postfix,
            is_lateral,
            span,
        },
        Subquery: boxed(value) TableSubquery {
            query,
            alias,
            pivot,
            postfix,
            is_lateral,
            span,
        },
        ParenthesizedJoin: boxed(value) ParenthesizedJoin {
            join,
            postfix,
            span,
        },
        GraphTable: boxed(value) GraphTableQuery {
            graph,
            body,
            alias,
            postfix,
            span,
        },
        GroupRows: boxed(value) GroupRows {
            alias,
            pivot,
            postfix,
            span,
        },
        PipeJoinLhsPlaceholder: tuple,
    }
}

dump_delegating!(TableExpr {
    Path, Tvf, Subquery, ParenthesizedJoin, Join, GraphTable, GroupRows
} else |d| {
    TableExpr::PipeJoinLhsPlaceholder(span) => d.line("PipeJoinLhsPlaceholder", *span),
});

/// What a [`TablePathExpression`] reads: a table name, or an array through `UNNEST`.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum TablePathBase {
    /// A table or array path such as `dataset.table` or `t.array_column`.
    Path(PathExpression),
    /// `UNNEST(array)`.
    Unnest(Box<UnnestExpression>),
    /// A string literal naming a table, as in `FROM 'a.csv'`, which BigQuery parses but rejects.
    StringLiteral(Box<Expr>),
}

impl TablePathBase {
    /// The base's byte range in the original SQL.
    pub fn span(&self) -> Span {
        match self {
            TablePathBase::Path(p) => p.span,
            TablePathBase::Unnest(u) => u.span,
            TablePathBase::StringLiteral(literal) => literal.span(),
        }
    }
}

dump_delegating!(TablePathBase {
    Path,
    Unnest,
    StringLiteral
});

node! {
    /// A table name or `UNNEST(...)` in `FROM`, with its hint, alias, `WITH OFFSET`,
    /// `FOR SYSTEM_TIME AS OF`, `PIVOT` or `UNPIVOT`, and postfix operators such as
    /// `TABLESAMPLE`.
    TablePathExpression {
        !base: {TablePathBase}, ?hint: Box<Hint>, ?alias: Alias, ?with_offset: Box<WithOffset>,
        ?for_system_time: Box<ForVersionClause>, ?pivot: Box<PivotOrUnpivot>,
        ..postfix: PostfixTableOperator,
    },
    /// `FOR SYSTEM_TIME AS OF timestamp`.
    ForVersionClause as "ForVersionClause(version_type=SYSTEM_TIME)" { !expr: Expr },
    /// `[LATERAL] (query) [AS alias]` in `FROM`, with optional `PIVOT` or `UNPIVOT` and postfix
    /// operators.
    TableSubquery {
        !query: Box<Query>, ?alias: Alias, ?pivot: Box<PivotOrUnpivot>,
        ..postfix: PostfixTableOperator, -is_lateral: bool,
    },
    /// `GROUP ROWS [AS alias]` in `FROM`.
    GroupRows { ?alias: Alias, ?pivot: Box<PivotOrUnpivot>, ..postfix: PostfixTableOperator },
    /// `(join)` in `FROM`, with optional postfix operators.
    ParenthesizedJoin { !join: TableExpr, ..postfix: PostfixTableOperator },
}

/// `left [NATURAL] [join_type] [HASH | LOOKUP] JOIN right [ON ... | USING (...)]`, or
/// `left, right`; `op_loc` spans the join keywords or comma.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
#[allow(missing_docs, reason = "named after GoogleSQL's parse tree")]
pub struct Join {
    pub join_type: JoinType,
    pub natural: bool,
    pub join_hint: Option<JoinHint>,
    pub left: Spine<TableExpr>,
    pub hint: Option<Hint>,
    pub right: TableExpr,
    pub op_loc: Span,
    pub condition: Option<JoinCondition>,
    pub span: Span,
}

impl TableExpr {
    fn spine_join(&self) -> Option<&Join> {
        self.spine_child()?;
        match self {
            TableExpr::Join(join) => Some(join),
            TableExpr::Path(_)
            | TableExpr::Tvf(_)
            | TableExpr::Subquery(_)
            | TableExpr::ParenthesizedJoin(_)
            | TableExpr::GraphTable(_)
            | TableExpr::GroupRows(_)
            | TableExpr::PipeJoinLhsPlaceholder(_) => {
                unreachable!("only a join heads a table-expression spine")
            }
        }
    }
}

impl Dump for Join {
    fn dump(&self, d: &mut Dumper) {
        d.spine(
            self,
            |j| j.left.spine_join(),
            |j, d| {
                let attrs: Vec<&str> = j
                    .natural
                    .then_some("NATURAL")
                    .into_iter()
                    .chain(j.join_type.label())
                    .chain(j.join_hint.map(JoinHint::label))
                    .collect();
                d.line(&labelled("Join", &attrs), j.span);
            },
            |j, d| {
                d.opt(j.hint.as_ref());
                d.line("Location", j.op_loc);
                j.right.dump(d);
                d.opt(j.condition.as_ref());
            },
            |j, d| j.left.dump(d),
        );
    }
}

labelled_enum! {
    /// The kind of a [`Join`].
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
    pub enum JoinType {
        /// `JOIN` without a type keyword, an inner join.
        Default => None,
        /// `INNER JOIN`
        Inner => Some("INNER"),
        /// `LEFT [OUTER] JOIN`
        Left => Some("LEFT"),
        /// `RIGHT [OUTER] JOIN`
        Right => Some("RIGHT"),
        /// `FULL [OUTER] JOIN`
        Full => Some("FULL"),
        /// `CROSS JOIN`
        Cross => Some("CROSS"),
        /// A comma between table expressions.
        Comma => Some("COMMA"),
    }
    pub(crate) fn label(self) -> Option<&'static str>;
}

impl JoinType {
    pub(crate) fn sql_name(self) -> &'static str {
        match self {
            JoinType::Default => "INNER",
            JoinType::Comma => ",",
            _ => self.label().unwrap_or("INNER"),
        }
    }
}

labelled_enum! {
    /// A join method keyword before `JOIN`.
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
    pub enum JoinHint {
        /// `HASH JOIN`
        Hash => "HASH",
        /// `LOOKUP JOIN`
        Lookup => "LOOKUP",
    }
    pub(crate) fn label(self) -> &'static str;
}

/// The condition of a [`Join`].
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
#[allow(missing_docs, reason = "named after GoogleSQL's parse tree")]
pub enum JoinCondition {
    /// `ON condition`.
    On { expr: Expr, span: Span },
    /// `USING (column, ...)`.
    Using {
        columns: Vec<Identifier>,
        span: Span,
    },
}

impl Dump for JoinCondition {
    fn dump(&self, d: &mut Dumper) {
        match self {
            JoinCondition::On { expr, span } => {
                d.wrap("OnClause", *span, expr);
            }
            JoinCondition::Using { columns, span } => {
                d.list_node("UsingClause", *span, columns);
            }
        }
    }
}
