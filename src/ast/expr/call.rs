use super::super::dump::{Dump, Dumper, node};
use super::super::{Expr, GroupBy, Having, LimitOffset, OptionsList, OrderBy, WhereClause};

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

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum NullHandling {
    Ignore,
    Respect,
}

node!(HavingModifier { -kind: HavingModifierKind, !expr: Expr });

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum HavingModifierKind {
    Max,
    Min,
}

node! {
    ClampedBetweenModifier { !low: Expr, !high: Expr },
    WithReportModifier { ?options: OptionsList },
}
