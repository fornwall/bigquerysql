#![allow(
    missing_docs,
    reason = "fields and variants are named after GoogleSQL's parse tree"
)]

use super::dump::{Dump, Dumper, dump_delegating, node};
use super::{Alias, Expr, Hint, NullOrder, OrderingDirection};

node!(
    /// `GROUP BY ...`; `and_order_by` marks the pipe form `GROUP AND ORDER BY`.
    GroupBy label: |n| if n.and_order_by {
        "GroupBy(and_order_by=true)"
    } else {
        "GroupBy"
    }, {
        ?hint: Hint, -and_order_by: bool, !kind: {GroupByKind},
    }
);

/// What a [`GroupBy`] groups by.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum GroupByKind {
    /// `GROUP BY ALL`.
    All(GroupByAll),
    /// `GROUP BY item, ...`.
    Items(Vec<GroupingItem>),
}

impl Dump for GroupByKind {
    fn dump(&self, d: &mut Dumper) {
        match self {
            GroupByKind::All(all) => all.dump(d),
            GroupByKind::Items(items) => d.each(items),
        }
    }
}

node!(
    /// The `ALL` of `GROUP BY ALL`.
    GroupByAll {}
);

node!(
    /// One `GROUP BY` item; the pipe operators allow an alias and an ordering suffix.
    GroupingItem {
        !kind: {GroupingItemKind}, ?alias: Alias, ?order: GroupingItemOrder,
    }
);

/// The grouping a [`GroupingItem`] contributes.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum GroupingItemKind {
    /// `()`, the grand total.
    Empty,
    /// A grouping expression.
    Expr(Expr),
    /// `ROLLUP(...)` or `CUBE(...)`.
    RollupOrCube(RollupOrCube),
    /// `GROUPING SETS (...)`.
    GroupingSets(GroupingSetList),
}

dump_delegating!(GroupingItemKind { Expr, RollupOrCube, GroupingSets } else |d| {
    GroupingItemKind::Empty => {}
});

node!(
    /// `ROLLUP(expression, ...)` or `CUBE(expression, ...)`.
    RollupOrCube label: |n| match n.kind {
        RollupOrCubeKind::Rollup => "Rollup",
        RollupOrCubeKind::Cube => "Cube",
    }, {
        -kind: RollupOrCubeKind, ..exprs: Expr,
    }
);

/// Whether a [`RollupOrCube`] is a `ROLLUP` or a `CUBE`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum RollupOrCubeKind {
    /// `ROLLUP`
    Rollup,
    /// `CUBE`
    Cube,
}

impl RollupOrCubeKind {
    pub(crate) fn keyword(self) -> &'static str {
        match self {
            RollupOrCubeKind::Rollup => "ROLLUP",
            RollupOrCubeKind::Cube => "CUBE",
        }
    }
}

node!(
    /// `GROUPING SETS (set, ...)`.
    GroupingSetList { ..sets: GroupingSet }
);

node!(
    /// One set of `GROUPING SETS`.
    GroupingSet { !kind: {GroupingSetKind} }
);

/// What a [`GroupingSet`] groups by.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum GroupingSetKind {
    /// `()`, the grand total.
    Empty,
    /// An expression, possibly a parenthesized list of columns.
    Expr(Expr),
    /// `ROLLUP(...)` or `CUBE(...)`.
    RollupOrCube(RollupOrCube),
}

dump_delegating!(GroupingSetKind { Expr, RollupOrCube } else |d| {
    GroupingSetKind::Empty => {}
});

node!(
    /// The `ASC` or `DESC` and `NULLS FIRST` or `NULLS LAST` after a pipe grouping item.
    GroupingItemOrder label: |n| {
        let direction = match n.direction {
            OrderingDirection::Unspecified => "UNSPECIFIED",
            OrderingDirection::Asc => "ASC",
            OrderingDirection::Desc => "DESC",
        };
        format!("GroupingItemOrder({direction})")
    }, {
        -direction: OrderingDirection, ?null_order: NullOrder,
    }
);
