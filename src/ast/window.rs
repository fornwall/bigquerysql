use super::node::node;
use super::{Expr, Identifier, OrderBy, PartitionBy};
use crate::labelled_enum::labelled_enum;

node! {
    /// A window, `([base_window] [PARTITION BY ...] [ORDER BY ...] [frame])`, or a bare window
    /// name after `OVER`.
    WindowSpecification {
        name: Option<Identifier>, partition_by: Option<PartitionBy>, order_by: Option<OrderBy>,
        frame: Option<WindowFrame>,
    },
    /// `{ROWS | RANGE} start` or `{ROWS | RANGE} BETWEEN start AND end`.
    WindowFrame { +unit: FrameUnit, start: WindowFrameExpr, end: Option<WindowFrameExpr> },
}

labelled_enum! {
    /// Whether a window frame counts rows or ordering-key values.
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
    pub enum FrameUnit {
        /// `ROWS`
        Rows => "ROWS",
        /// `RANGE`
        Range => "RANGE",
    }
    pub(super) fn label(self) -> &'static str;
}

node! {
    /// One bound of a window frame; `offset` is set for the `OFFSET` boundaries.
    WindowFrameExpr { +boundary: BoundaryType, offset: Option<Expr> },
}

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
    pub(super) fn label(self) -> &'static str;
}

node! {
    /// `WINDOW name AS (...), ...`.
    WindowClause { definitions: Vec<WindowDefinition> },
    /// `name AS (window)` in a `WINDOW` clause.
    WindowDefinition { name: Identifier, window: WindowSpecification },
}
