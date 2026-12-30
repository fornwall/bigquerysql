use super::super::node::{Nodes, node, with_modifiers};
use super::super::visit::Node;
use super::super::{
    Expr, GroupBy, Having, Hint, LimitOffset, OptionsList, OrderBy, PathExpression, WhereClause,
};
use crate::spine::Spine;

node! {
    /// `name([DISTINCT] argument, ... [modifiers])`; `chained_base` holds `x` in a chained call
    /// such as `x.f()` or `x.(path.f)()`.
    FunctionCall {
        name: PathExpression,
        chained_base: Option<Spine<Expr>>,
        args: Vec<Expr>,
        -distinct: bool,
        modifiers: Option<Box<CallModifiers>>,
        hint: Option<Box<Hint>>,
    } as with_modifiers(
        "FunctionCall",
        &[
            distinct.then_some("distinct=true"),
            chained_base.is_some().then_some("is_chained_call=true"),
        ],
    ),
}

/// The clauses a function call may carry inside its parentheses after the arguments, such as
/// `IGNORE NULLS`, `ORDER BY` and `LIMIT`.
#[derive(Debug, Default)]
#[allow(missing_docs, reason = "named after GoogleSQL's parse tree")]
pub struct CallModifiers {
    pub null_handling: Option<NullHandling>,
    pub where_clause: Option<WhereClause>,
    pub having_modifier: Option<HavingModifier>,
    pub group_by: Option<GroupBy>,
    pub having: Option<Having>,
    pub clamped_between: Option<ClampedBetweenModifier>,
    pub with_report: Option<WithReportModifier>,
    pub order_by: Option<OrderBy>,
    pub limit_offset: Option<LimitOffset>,
}

impl Nodes for CallModifiers {
    fn push_nodes<'a>(&'a self, out: &mut Vec<Node<'a>>) {
        self.where_clause.push_nodes(out);
        self.having_modifier.push_nodes(out);
        self.group_by.push_nodes(out);
        self.having.push_nodes(out);
        self.clamped_between.push_nodes(out);
        self.with_report.push_nodes(out);
        self.order_by.push_nodes(out);
        self.limit_offset.push_nodes(out);
    }
}

/// How an aggregate or window function treats `NULL` inputs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum NullHandling {
    /// `IGNORE NULLS`
    Ignore,
    /// `RESPECT NULLS`
    Respect,
}
use crate::labelled_enum::labelled_enum;

node! {
    /// `HAVING MAX expression` or `HAVING MIN expression` in an aggregate call.
    HavingModifier { -kind: HavingModifierKind, expr: Expr },
}

labelled_enum! {
    /// Which extreme a [`HavingModifier`] keeps.
    pub enum HavingModifierKind {
        /// `HAVING MAX`
        Max => "MAX",
        /// `HAVING MIN`
        Min => "MIN",
    }
    pub fn label(self) -> &'static str;
}

node! {
    /// `CLAMPED BETWEEN low AND high` in a differentially private aggregate call.
    ClampedBetweenModifier { low: Expr, high: Expr },
    /// `WITH REPORT [OPTIONS (...)]` in a differentially private aggregate call.
    WithReportModifier { options: Option<OptionsList> },
}
