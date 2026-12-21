use super::node::node;
use super::{Alias, Expr, Hint, NullOrder, OrderingDirection};
use crate::labelled_enum::labelled_enum;

node! {
    /// `GROUP BY ...`; `and_order_by` marks the pipe form `GROUP AND ORDER BY`.
    GroupBy {
        hint: Option<Hint>, -and_order_by: bool, kind: GroupByKind,
    } as if *and_order_by { "GroupBy(and_order_by=true)" } else { "GroupBy" },
    /// What a [`GroupBy`] groups by.
    kind GroupByKind {
        /// `GROUP BY ALL`.
        All(GroupByAll),
        /// `GROUP BY item, ...`.
        Items(Vec<GroupingItem>),
    },
    /// The `ALL` of `GROUP BY ALL`.
    GroupByAll {},
    /// One `GROUP BY` item; the pipe operators allow an alias and an ordering suffix.
    GroupingItem {
        kind: GroupingItemKind, alias: Option<Alias>, order: Option<GroupingItemOrder>,
    },
    /// The grouping a [`GroupingItem`] contributes.
    kind GroupingItemKind {
        /// `()`, the grand total.
        Empty,
        /// A grouping expression.
        Expr(Expr),
        /// `ROLLUP(...)` or `CUBE(...)`.
        RollupOrCube(RollupOrCube),
        /// `GROUPING SETS (...)`.
        GroupingSets(GroupingSetList),
    },
    /// `ROLLUP(expression, ...)` or `CUBE(expression, ...)`.
    RollupOrCube { -kind: RollupOrCubeKind, exprs: Vec<Expr> } as match kind {
        RollupOrCubeKind::Rollup => "Rollup",
        RollupOrCubeKind::Cube => "Cube",
    },
}

labelled_enum! {
    /// Whether a [`RollupOrCube`] is a `ROLLUP` or a `CUBE`.
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
    pub enum RollupOrCubeKind {
        /// `ROLLUP`
        Rollup => "ROLLUP",
        /// `CUBE`
        Cube => "CUBE",
    }
    pub(crate) fn keyword(self) -> &'static str;
}

node! {
    /// `GROUPING SETS (set, ...)`.
    list GroupingSetList { GroupingSet },
    /// One set of `GROUPING SETS`.
    GroupingSet { kind: GroupingSetKind },
    /// What a [`GroupingSet`] groups by.
    kind GroupingSetKind {
        /// `()`, the grand total.
        Empty,
        /// An expression, possibly a parenthesized list of columns.
        Expr(Expr),
        /// `ROLLUP(...)` or `CUBE(...)`.
        RollupOrCube(RollupOrCube),
    },
    /// The `ASC` or `DESC` and `NULLS FIRST` or `NULLS LAST` after a pipe grouping item.
    GroupingItemOrder {
        -direction: OrderingDirection, null_order: Option<NullOrder>,
    } as match direction {
        OrderingDirection::Unspecified => "GroupingItemOrder(UNSPECIFIED)",
        OrderingDirection::Asc => "GroupingItemOrder(ASC)",
        OrderingDirection::Desc => "GroupingItemOrder(DESC)",
    },
}
