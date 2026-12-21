use super::node::node;
use super::{
    Alias, Expr, FromClause, GroupBy, GroupingItemOrder, Hint, Identifier, IdentifierOrUnpackList,
    OptionsList, PathExpression, WindowClause,
};
use crate::error::Span;

node! {
    /// One `SELECT` block: `SELECT [DISTINCT] ... [FROM ...] [WHERE ...] [GROUP BY ...] ...`.
    Select {
        hint: Option<Hint>, -distinct: bool, with_modifier: Option<WithModifier>,
        select_as: Option<SelectAs>, select_list: SelectList, from: Option<FromClause>,
        where_clause: Option<WhereClause>, group_by: Option<GroupBy>, having: Option<Having>,
        qualify: Option<Qualify>, window_clause: Option<WindowClause>,
    } as if *distinct {
        "Select(distinct=true)"
    } else {
        "Select"
    },
}

impl Select {
    pub(crate) fn over_list(select_list: SelectList, span: Span) -> Select {
        Select {
            hint: None,
            distinct: false,
            with_modifier: None,
            select_as: None,
            select_list,
            from: None,
            where_clause: None,
            group_by: None,
            having: None,
            qualify: None,
            window_clause: None,
            span,
        }
    }
}

node! {
    /// `SELECT WITH kind [OPTIONS (...)]`, as in `SELECT WITH DIFFERENTIAL_PRIVACY`.
    WithModifier { kind: Identifier, options: Option<OptionsList> },
    /// `SELECT AS STRUCT`, `SELECT AS VALUE` or `SELECT AS type_name`.
    SelectAs { mode: SelectAsMode } as match mode {
        SelectAsMode::Struct => "SelectAs(as_mode=STRUCT)",
        SelectAsMode::Value => "SelectAs(as_mode=VALUE)",
        SelectAsMode::TypeName(_) => "SelectAs",
    },
    /// What a [`SelectAs`] produces.
    kind SelectAsMode {
        /// `AS STRUCT`
        Struct,
        /// `AS VALUE`
        Value,
        /// `AS type_name`
        TypeName(PathExpression),
    },
    /// `WHERE condition`.
    WhereClause { expr: Expr },
    /// `HAVING condition`.
    Having { expr: Expr },
    /// `QUALIFY condition`.
    Qualify { expr: Expr },
    /// The items of a `SELECT` list, or of another clause written like one.
    list SelectList { SelectColumn },
    /// One item of a select list.
    enum SelectColumn {
        /// `expression [[AS] alias]`; `order` is set only in pipe aggregate lists.
        Expr {
            expr: Expr,
            alias: Option<Alias>,
            order: Option<GroupingItemOrder>,
        } as "SelectColumn",
        /// `*`.
        Star(Star),
        /// `* EXCEPT (...)` or `* REPLACE (...)`.
        StarWithModifiers(StarWithModifiers),
        /// `expression.*`.
        DotStar(DotStar),
        /// `expression.* EXCEPT (...)` or `expression.* REPLACE (...)`.
        DotStarWithModifiers(DotStarWithModifiers),
    } as "SelectColumn",
    /// `*` as a select list item.
    Star {} as "Star(*)",
    /// `*` with its `EXCEPT` and `REPLACE` modifiers.
    StarWithModifiers { modifiers: StarModifiers },
    /// `expression.*`.
    DotStar { expr: Expr },
    /// `expression.*` with its `EXCEPT` and `REPLACE` modifiers.
    DotStarWithModifiers { expr: Expr, modifiers: StarModifiers },
    /// The `EXCEPT (...)` and `REPLACE (...)` after `*` or `expression.*`.
    StarModifiers { except: Option<StarExceptList>, replace_items: Vec<StarReplaceItem> },
    /// `EXCEPT (column, ...)` after `*`.
    StarExceptList { columns: IdentifierOrUnpackList },
    /// One `expression AS column` of `* REPLACE (...)`.
    StarReplaceItem { expr: Expr, name: Identifier },
}
