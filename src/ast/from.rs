use crate::labelled_enum::labelled_enum;

use super::node::{node, with_modifiers};
use super::{
    Alias, Expr, GraphTableQuery, Hint, Identifier, Location, PathExpression, PivotOrUnpivot,
    PostfixTableOperator, Query, Tvf, UnnestExpression, WithOffset,
};
use crate::error::Span;
use crate::spine::{Spine, SpineNode};

node! {
    /// `FROM table_expression`.
    FromClause { table: TableExpr },
    /// A table expression in `FROM`, or the right side of a join.
    enum TableExpr {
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
        PipeJoinLhsPlaceholder {},
    },
}

// A long list of joins nests in the left input.
impl SpineNode for TableExpr {
    fn spine_child(&self) -> Option<&Self> {
        match self {
            TableExpr::Join(join) => Some(&join.left),
            _ => None,
        }
    }

    fn take_spine_child(&mut self) -> Option<Self> {
        match self {
            TableExpr::Join(join) => {
                let span = Span { start: 0, end: 0 };
                let empty = TableExpr::PipeJoinLhsPlaceholder { span };
                Some(std::mem::replace(&mut join.left, empty))
            }
            _ => None,
        }
    }
}

node! {
    /// What a [`TablePathExpression`] reads: a table name, or an array through `UNNEST`.
    enum TablePathBase {
        /// A table or array path such as `dataset.table` or `t.array_column`.
        Path(PathExpression),
        /// `UNNEST(array)`.
        Unnest(Box<UnnestExpression>),
        /// A string literal naming a table, as in `FROM 'a.csv'`, which BigQuery parses but does
        /// not support.
        StringLiteral(Box<Expr>),
    },
    /// A table name or `UNNEST(...)` in `FROM`, with its hint, alias, `WITH OFFSET`,
    /// `FOR SYSTEM_TIME AS OF`, `PIVOT` or `UNPIVOT`, and postfix operators such as
    /// `TABLESAMPLE`.
    TablePathExpression {
        base: TablePathBase, hint: Option<Box<Hint>>, at_version: Option<AtVersionClause>,
        alias: Option<Alias>, with_offset: Option<Box<WithOffset>>,
        for_system_time: Option<Box<ForVersionClause>>, pivot: Option<Box<PivotOrUnpivot>>,
        postfix: Vec<PostfixTableOperator>,
    },
    /// `FOR SYSTEM_TIME AS OF timestamp`, or one of the forms with another [`VersionType`].
    ForVersionClause { expr: Expr, -version_type: VersionType } as format!(
        "ForVersionClause(version_type={})", version_type.label(),
    ),
    /// `AT (name => value, ...)` after a table, which BigQuery parses but does not support.
    AtVersionClause {},
    /// `[LATERAL] (query) [AS alias]` in `FROM`, with optional `PIVOT` or `UNPIVOT` and postfix
    /// operators.
    TableSubquery {
        query: Box<Query>, alias: Option<Alias>, pivot: Option<Box<PivotOrUnpivot>>,
        postfix: Vec<PostfixTableOperator>, -is_lateral: bool,
    },
    /// `GROUP ROWS [AS alias]` in `FROM`.
    GroupRows {
        alias: Option<Alias>, pivot: Option<Box<PivotOrUnpivot>>,
        postfix: Vec<PostfixTableOperator>,
    },
    /// `(join)` in `FROM`, with optional postfix operators.
    ParenthesizedJoin { join: TableExpr, postfix: Vec<PostfixTableOperator> },
    /// `left [NATURAL] [join_type] [HASH | LOOKUP] JOIN right [ON ... | USING (...)]`, or
    /// `left, right`; `op_loc` spans the join keywords or comma.
    Join {
        left: Spine<TableExpr>, hint: Option<Hint>, op_loc: Location, right: TableExpr,
        condition: Option<JoinCondition>, -natural: bool, -join_type: JoinType,
        -join_hint: Option<JoinHint>,
    } as with_modifiers(
        "Join",
        &[natural.then_some("NATURAL"), join_type.label(), join_hint.map(JoinHint::label)],
    ),
}

labelled_enum! {
    /// What a [`ForVersionClause`] selects the version of a table by.
    pub enum VersionType {
        /// `SYSTEM_TIME`
        SystemTime => "SYSTEM_TIME",
        /// `TIMESTAMP`, which BigQuery parses but does not support.
        Timestamp => "TIMESTAMP",
        /// `VERSION`, which BigQuery parses but does not support.
        Version => "VERSION",
    }
    pub(crate) fn label(self) -> &'static str;
}

labelled_enum! {
    /// The kind of a [`Join`].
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
    pub enum JoinHint {
        /// `HASH JOIN`
        Hash => "HASH",
        /// `LOOKUP JOIN`
        Lookup => "LOOKUP",
    }
    pub(crate) fn label(self) -> &'static str;
}

node! {
    /// The condition of a [`Join`].
    enum JoinCondition {
        /// `ON condition`.
        On { expr: Expr } as "OnClause",
        /// `USING (column, ...)`.
        Using {
            columns: Vec<Identifier>,
        } as "UsingClause",
    },
}
