use super::super::node::{Nodes, node};
use super::super::visit::Node;
use super::super::{Expr, GroupBy, Having, LimitOffset, OptionsList, OrderBy, WhereClause};

/// The clauses a function call may carry inside its parentheses after the arguments, such as
/// `IGNORE NULLS`, `ORDER BY` and `LIMIT`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash)]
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

impl CallModifiers {
    /// Whether no modifier is written.
    pub fn is_empty(&self) -> bool {
        let mut nodes = Vec::new();
        self.push_nodes(&mut nodes);
        self.null_handling.is_none() && nodes.is_empty()
    }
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
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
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
