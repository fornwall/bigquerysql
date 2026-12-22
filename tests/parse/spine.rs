use std::hash::{DefaultHasher, Hash, Hasher};

use bigquerysql::Span;
use bigquerysql::ast::{
    BinaryOp, Expr, Join, JoinHint, JoinType, QueryBody, QueryPrimary, Spine, StatementKind,
    TableExpr,
};
use bigquerysql::parse;

fn hash<T: Hash>(value: &T) -> u64 {
    let mut hasher = DefaultHasher::new();
    value.hash(&mut hasher);
    hasher.finish()
}

fn leaf(text: &str) -> Expr {
    Expr::IntLiteral {
        value: text.parse().ok(),
        span: Span::new(0, 1),
    }
}

fn link(left: Expr, op: BinaryOp, right: Expr) -> Expr {
    Expr::Binary {
        op,
        left: Spine::new(left),
        right: Box::new(right),
        span: Span::new(0, 1),
    }
}

/// `1+1+…`, but with `op` and `right` at the level `odd`.
fn chain_except(links: usize, odd: usize, op: BinaryOp, right: &str) -> Expr {
    (0..links).fold(leaf("1"), |left, level| {
        if level == odd {
            link(left, op, leaf(right))
        } else {
            link(left, BinaryOp::Add, leaf("1"))
        }
    })
}

fn chain(links: usize) -> Expr {
    chain_except(links, links, BinaryOp::Add, "1")
}

#[test]
fn a_spine_link_is_the_box_it_replaces() {
    let mut held = Spine::new(chain(2));

    assert_eq!(held.span(), Span::new(0, 1));
    assert!(matches!(*held, Expr::Binary { .. }));

    let leafy = Spine::new(leaf("7"));
    assert_eq!(format!("{leafy:?}"), format!("{:?}", *leafy));

    let copy = held.clone();
    assert_eq!(copy, held);
    assert_ne!(copy, leafy);

    *held = leaf("7");
    assert_eq!(*held, leaf("7"));
    assert_eq!(held, leafy);
}

#[test]
fn chains_that_differ_in_length_or_at_any_level_compare_and_hash_unequal() {
    let mut chains: Vec<Expr> = (0..8).chain([5_000, 5_001]).map(chain).collect();
    for odd in 0..6 {
        for (op, right) in [
            (BinaryOp::Sub, "1"),
            (BinaryOp::Add, "2"),
            (BinaryOp::Sub, "2"),
        ] {
            chains.push(chain_except(6, odd, op, right));
        }
    }
    chains.push((0..6).fold(leaf("2"), |left, _| link(left, BinaryOp::Add, leaf("1"))));
    for (i, a) in chains.iter().enumerate() {
        assert_eq!(hash(&a.clone()), hash(a));
        assert_eq!(format!("{:?}", a.clone()), format!("{a:?}"));
        for (j, b) in chains.iter().enumerate() {
            assert_eq!(a == b, i == j);
            assert_eq!(hash(a) == hash(b), i == j);
        }
    }
}

fn join_chain() -> TableExpr {
    let sql = "select 1 from a join b on x join @{k=1} c on y join d on z";
    let stmt = parse(sql).expect("a join chain parses");
    let StatementKind::Query(query) = &stmt.kind else {
        panic!("a query statement")
    };
    let QueryBody::Primary(QueryPrimary::Select(select)) = &query.query.body else {
        panic!("a select")
    };
    select.from.as_ref().expect("a FROM clause").table.clone()
}

fn join_chain_with(change: fn(&mut Join)) -> TableExpr {
    let mut table = join_chain();
    let TableExpr::Join(head) = &mut table else {
        panic!("a join heads the chain")
    };
    let TableExpr::Join(node) = &mut *head.left else {
        panic!("a join sits below the chain head")
    };
    assert!(matches!(&*node.left, TableExpr::Join(_)));
    change(node);
    table
}

#[test]
fn every_field_of_a_join_in_a_chain_is_compared_and_hashed() {
    let base = join_chain();
    let changes: [fn(&mut Join); 8] = [
        |j| j.join_type = JoinType::Left,
        |j| j.natural = !j.natural,
        |j| j.join_hint = Some(JoinHint::Lookup),
        |j| j.hint = None,
        |j| j.right = TableExpr::PipeJoinLhsPlaceholder { span: j.span },
        |j| j.op_loc.span = Span::new(0, 0),
        |j| j.condition = None,
        |j| j.span = Span::new(0, 0),
    ];
    for (field, change) in changes.into_iter().enumerate() {
        let other = join_chain_with(change);
        assert_ne!(other, base, "change {field}");
        assert_ne!(hash(&other), hash(&base), "change {field}");
    }
}
