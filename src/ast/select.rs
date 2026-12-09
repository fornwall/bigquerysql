use super::dump::{Dump, Dumper};
use super::node::node;
use super::{
    Alias, Expr, FromClause, GroupBy, GroupingItemOrder, Hint, Identifier, IdentifierOrUnpack,
    OptionsList, PathExpression, WindowClause,
};
use crate::error::Span;

/// One `SELECT` block: `SELECT [DISTINCT] ... [FROM ...] [WHERE ...] [GROUP BY ...] ...`.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
#[allow(missing_docs, reason = "named after GoogleSQL's parse tree")]
pub struct Select {
    pub hint: Option<Hint>,
    pub distinct: bool,
    pub with_modifier: Option<WithModifier>,
    pub select_as: Option<SelectAs>,
    pub select_list: Vec<SelectColumn>,
    pub select_list_span: Span,
    pub from: Option<FromClause>,
    pub where_clause: Option<WhereClause>,
    pub group_by: Option<GroupBy>,
    pub having: Option<Having>,
    pub qualify: Option<Qualify>,
    pub window_clause: Option<WindowClause>,
    pub span: Span,
}

impl Select {
    pub(crate) fn over_list(
        select_list: Vec<SelectColumn>,
        select_list_span: Span,
        span: Span,
    ) -> Select {
        Select {
            hint: None,
            distinct: false,
            with_modifier: None,
            select_as: None,
            select_list,
            select_list_span,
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

impl Dump for Select {
    fn dump(&self, d: &mut Dumper) {
        if self.distinct {
            d.line("Select(distinct=true)", self.span);
        } else {
            d.line("Select", self.span);
        }
        d.child(|d| {
            d.opt(self.hint.as_ref());
            d.opt(self.with_modifier.as_ref());
            d.opt(self.select_as.as_ref());
            d.list_node("SelectList", self.select_list_span, &self.select_list);
            d.opt(self.from.as_ref());
            d.opt(self.where_clause.as_ref());
            d.opt(self.group_by.as_ref());
            d.opt(self.having.as_ref());
            d.opt(self.qualify.as_ref());
            d.opt(self.window_clause.as_ref());
        });
    }
}

node!(
    /// `SELECT WITH kind [OPTIONS (...)]`, as in `SELECT WITH DIFFERENTIAL_PRIVACY`.
    WithModifier { !kind: Identifier, ?options: OptionsList }
);

node!(
    /// `SELECT AS STRUCT`, `SELECT AS VALUE` or `SELECT AS type_name`.
    SelectAs label: |n| match n.mode {
        SelectAsMode::Struct => "SelectAs(as_mode=STRUCT)",
        SelectAsMode::Value => "SelectAs(as_mode=VALUE)",
        SelectAsMode::TypeName(_) => "SelectAs",
    }, {
        !mode: {SelectAsMode},
    }
);

/// What a [`SelectAs`] produces.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum SelectAsMode {
    /// `AS STRUCT`
    Struct,
    /// `AS VALUE`
    Value,
    /// `AS type_name`
    TypeName(PathExpression),
}

impl Dump for SelectAsMode {
    fn dump(&self, d: &mut Dumper) {
        match self {
            SelectAsMode::Struct | SelectAsMode::Value => {}
            SelectAsMode::TypeName(path) => path.dump(d),
        }
    }
}

node! {
    /// `WHERE condition`.
    WhereClause { !expr: Expr },
    /// `HAVING condition`.
    Having { !expr: Expr },
    /// `QUALIFY condition`.
    Qualify { !expr: Expr },
}

/// One item of a select list.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
#[allow(missing_docs, reason = "named after GoogleSQL's parse tree")]
pub enum SelectColumn {
    /// `expression [[AS] alias]`; `order` is set only in pipe aggregate lists.
    Expr {
        expr: Expr,
        alias: Option<Alias>,
        order: Option<GroupingItemOrder>,
        span: Span,
    },
    /// `*`.
    Star { span: Span },
    /// `* EXCEPT (...)` or `* REPLACE (...)`.
    StarWithModifiers {
        modifiers: StarModifiers,
        span: Span,
    },
    /// `expression.*`.
    DotStar { expr: Expr, span: Span },
    /// `expression.* EXCEPT (...)` or `expression.* REPLACE (...)`.
    DotStarWithModifiers {
        expr: Expr,
        modifiers: StarModifiers,
        span: Span,
    },
}

impl Dump for SelectColumn {
    fn dump(&self, d: &mut Dumper) {
        d.line("SelectColumn", self.span());
        d.child(|d| match self {
            SelectColumn::Expr {
                expr, alias, order, ..
            } => {
                expr.dump(d);
                d.opt(alias.as_ref());
                d.opt(order.as_ref());
            }
            SelectColumn::Star { span } => d.line("Star(*)", *span),
            SelectColumn::StarWithModifiers { modifiers, span } => {
                d.wrap("StarWithModifiers", *span, modifiers);
            }
            SelectColumn::DotStar { expr, span } => d.wrap("DotStar", *span, expr),
            SelectColumn::DotStarWithModifiers {
                expr,
                modifiers,
                span,
            } => d.pair("DotStarWithModifiers", *span, expr, modifiers),
        });
    }
}

node!(
    /// The `EXCEPT (...)` and `REPLACE (...)` after `*` or `expression.*`.
    StarModifiers { ?except: StarExceptList, ..replace_items: StarReplaceItem }
);

/// `EXCEPT (column, ...)` after `*`.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
#[allow(missing_docs, reason = "named after GoogleSQL's parse tree")]
pub struct StarExceptList {
    pub columns: Vec<IdentifierOrUnpack>,
    pub list_span: Span,
    pub span: Span,
}

impl Dump for StarExceptList {
    fn dump(&self, d: &mut Dumper) {
        d.line("StarExceptList", self.span);
        d.child(|d| d.list_node("ExpressionList", self.list_span, &self.columns));
    }
}

node!(
    /// One `expression AS column` of `* REPLACE (...)`.
    StarReplaceItem { !expr: Expr, !name: Identifier }
);
