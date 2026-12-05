use crate::labelled_enum::labelled_enum;
use std::fmt;
use std::hash::{Hash, Hasher};

use super::create::labelled;
use super::dump::{Dump, Dumper, dump_delegating, node};
use super::{
    Alias, Expr, GraphTableQuery, Hint, Identifier, PathExpression, PivotOrUnpivot,
    PostfixTableOperator, Query, Tvf, UnnestExpression, WithOffset,
};
use crate::error::Span;
use crate::spine::{Holes, Spine, SpineHash, SpineNode, held_spine_variants};

node!(FromClause { !table: TableExpr });

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum TableExpr {
    Path(Box<TablePathExpression>),
    Tvf(Box<Tvf>),
    Subquery(Box<TableSubquery>),
    ParenthesizedJoin(Box<ParenthesizedJoin>),
    Join(Box<Join>),
    GraphTable(Box<GraphTableQuery>),
    GroupRows(Box<GroupRows>),
    PipeJoinLhsPlaceholder(Span),
}

impl TableExpr {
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

held_spine_variants! {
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

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum TablePathBase {
    Path(PathExpression),
    Unnest(Box<UnnestExpression>),
}

impl TablePathBase {
    pub fn span(&self) -> Span {
        match self {
            TablePathBase::Path(p) => p.span,
            TablePathBase::Unnest(u) => u.span,
        }
    }
}

dump_delegating!(TablePathBase { Path, Unnest });

node! {
    TablePathExpression {
        !base: {TablePathBase}, ?hint: Box<Hint>, ?alias: Alias, ?with_offset: Box<WithOffset>,
        ?for_system_time: Box<ForVersionClause>, ?pivot: Box<PivotOrUnpivot>,
        ..postfix: PostfixTableOperator,
    },
    ForVersionClause as "ForVersionClause(version_type=SYSTEM_TIME)" { !expr: Expr },
    TableSubquery {
        !query: Box<Query>, ?alias: Alias, ?pivot: Box<PivotOrUnpivot>,
        ..postfix: PostfixTableOperator, -is_lateral: bool,
    },
    GroupRows { ?alias: Alias, ?pivot: Box<PivotOrUnpivot>, ..postfix: PostfixTableOperator },
    ParenthesizedJoin { !join: TableExpr, ..postfix: PostfixTableOperator },
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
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
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
    pub enum JoinType {
        Default => None,
        Inner => Some("INNER"),
        Left => Some("LEFT"),
        Right => Some("RIGHT"),
        Full => Some("FULL"),
        Cross => Some("CROSS"),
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
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
    pub enum JoinHint {
        Hash => "HASH",
        Lookup => "LOOKUP",
    }
    pub(crate) fn label(self) -> &'static str;
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum JoinCondition {
    On {
        expr: Expr,
        span: Span,
    },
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
