#![allow(
    missing_docs,
    reason = "fields and variants are named after GoogleSQL's parse tree"
)]

use super::dump::{Dump, Dumper, node};
use super::{Expr, Identifier, OrderBy, PartitionBy};
use crate::labelled_enum::labelled_enum;

node!(
    /// A window, `([base_window] [PARTITION BY ...] [ORDER BY ...] [frame])`, or a bare window
    /// name after `OVER`.
    WindowSpecification {
        ?name: Identifier, ?partition_by: PartitionBy, ?order_by: OrderBy, ?frame: WindowFrame,
    }
);

node!(
    /// `{ROWS | RANGE} start` or `{ROWS | RANGE} BETWEEN start AND end`.
    WindowFrame label: |n| format!("WindowFrame({})", n.unit.label()), {
        -unit: FrameUnit, !start: WindowFrameExpr, ?end: WindowFrameExpr,
    }
);

labelled_enum! {
    /// Whether a window frame counts rows or ordering-key values.
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
    pub enum FrameUnit {
        /// `ROWS`
        Rows => "ROWS",
        /// `RANGE`
        Range => "RANGE",
    }
    fn label(self) -> &'static str;
}

node!(
    /// One bound of a window frame; `offset` is set for the `OFFSET` boundaries.
    WindowFrameExpr label: |n| format!("WindowFrameExpr({})", n.boundary.label()), {
        -boundary: BoundaryType, ?offset: Expr,
    }
);

labelled_enum! {
    /// The kind of a window frame bound.
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
    pub enum BoundaryType {
        /// `UNBOUNDED PRECEDING`
        UnboundedPreceding => "UNBOUNDED PRECEDING",
        /// `offset PRECEDING`
        OffsetPreceding => "OFFSET PRECEDING",
        /// `CURRENT ROW`
        CurrentRow => "CURRENT ROW",
        /// `offset FOLLOWING`
        OffsetFollowing => "OFFSET FOLLOWING",
        /// `UNBOUNDED FOLLOWING`
        UnboundedFollowing => "UNBOUNDED FOLLOWING",
    }
    fn label(self) -> &'static str;
}

node! {
    /// `WINDOW name AS (...), ...`.
    WindowClause { ..definitions: WindowDefinition },
    /// `name AS (window)` in a `WINDOW` clause.
    WindowDefinition { !name: Identifier, !window: WindowSpecification },
}
