use super::dump::{Dump, Dumper, dump_delegating, node};
use super::{Alias, Expr, Hint, NullOrder, OrderingDirection};

node!(GroupBy label: |n| if n.and_order_by {
    "GroupBy(and_order_by=true)"
} else {
    "GroupBy"
}, {
    ?hint: Hint, -and_order_by: bool, !kind: {GroupByKind},
});

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum GroupByKind {
    All(GroupByAll),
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

node!(GroupByAll {});

node!(GroupingItem {
    !kind: {GroupingItemKind}, ?alias: Alias, ?order: GroupingItemOrder,
});

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum GroupingItemKind {
    Empty,
    Expr(Expr),
    RollupOrCube(RollupOrCube),
    GroupingSets(GroupingSetList),
}

dump_delegating!(GroupingItemKind { Expr, RollupOrCube, GroupingSets } else |d| {
    GroupingItemKind::Empty => {}
});

node!(RollupOrCube label: |n| match n.kind {
    RollupOrCubeKind::Rollup => "Rollup",
    RollupOrCubeKind::Cube => "Cube",
}, {
    -kind: RollupOrCubeKind, ..exprs: Expr,
});

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum RollupOrCubeKind {
    Rollup,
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

node!(GroupingSetList { ..sets: GroupingSet });

node!(GroupingSet { !kind: {GroupingSetKind} });

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum GroupingSetKind {
    Empty,
    Expr(Expr),
    RollupOrCube(RollupOrCube),
}

dump_delegating!(GroupingSetKind { Expr, RollupOrCube } else |d| {
    GroupingSetKind::Empty => {}
});

node!(GroupingItemOrder label: |n| {
    let direction = match n.direction {
        OrderingDirection::Unspecified => "UNSPECIFIED",
        OrderingDirection::Asc => "ASC",
        OrderingDirection::Desc => "DESC",
    };
    format!("GroupingItemOrder({direction})")
}, {
    -direction: OrderingDirection, ?null_order: NullOrder,
});
