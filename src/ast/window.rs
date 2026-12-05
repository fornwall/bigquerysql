use super::dump::{Dump, Dumper, node};
use super::{Expr, Identifier, OrderBy, PartitionBy};
use crate::labelled_enum::labelled_enum;

node!(WindowSpecification {
    ?name: Identifier, ?partition_by: PartitionBy, ?order_by: OrderBy, ?frame: WindowFrame,
});

node!(WindowFrame label: |n| format!("WindowFrame({})", n.unit.label()), {
    -unit: FrameUnit, !start: WindowFrameExpr, ?end: WindowFrameExpr,
});

labelled_enum! {
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
    pub enum FrameUnit {
        Rows => "ROWS",
        Range => "RANGE",
    }
    fn label(self) -> &'static str;
}

node!(WindowFrameExpr label: |n| format!("WindowFrameExpr({})", n.boundary.label()), {
    -boundary: BoundaryType, ?offset: Expr,
});

labelled_enum! {
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
    pub enum BoundaryType {
        UnboundedPreceding => "UNBOUNDED PRECEDING",
        OffsetPreceding => "OFFSET PRECEDING",
        CurrentRow => "CURRENT ROW",
        OffsetFollowing => "OFFSET FOLLOWING",
        UnboundedFollowing => "UNBOUNDED FOLLOWING",
    }
    fn label(self) -> &'static str;
}

node! {
    WindowClause { ..definitions: WindowDefinition },
    WindowDefinition { !name: Identifier, !window: WindowSpecification },
}
