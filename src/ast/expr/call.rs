#![allow(
    missing_docs,
    reason = "fields and variants are named after GoogleSQL's parse tree"
)]

use super::super::dump::{Dump, Dumper, node};
use super::super::{Expr, GroupBy, Having, LimitOffset, OptionsList, OrderBy, WhereClause};

/// The clauses a function call may carry inside its parentheses after the arguments, such as
/// `IGNORE NULLS`, `ORDER BY` and `LIMIT`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash)]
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
        *self == Self::default()
    }
}

impl Dump for CallModifiers {
    fn dump(&self, d: &mut Dumper) {
        d.opt(self.where_clause.as_ref());
        d.opt(self.having_modifier.as_ref());
        d.opt(self.group_by.as_ref());
        d.opt(self.having.as_ref());
        d.opt(self.clamped_between.as_ref());
        d.opt(self.with_report.as_ref());
        d.opt(self.order_by.as_ref());
        d.opt(self.limit_offset.as_ref());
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

node!(
    /// `HAVING MAX expression` or `HAVING MIN expression` in an aggregate call.
    HavingModifier { -kind: HavingModifierKind, !expr: Expr }
);

/// Which extreme a [`HavingModifier`] keeps.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum HavingModifierKind {
    /// `HAVING MAX`
    Max,
    /// `HAVING MIN`
    Min,
}

node! {
    /// `CLAMPED BETWEEN low AND high` in a differentially private aggregate call.
    ClampedBetweenModifier { !low: Expr, !high: Expr },
    /// `WITH REPORT [OPTIONS (...)]` in a differentially private aggregate call.
    WithReportModifier { ?options: OptionsList },
}
