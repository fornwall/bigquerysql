use std::hash::{DefaultHasher, Hash, Hasher};

use bigquerysql::Span;
use bigquerysql::ast::visit::Visitable as _;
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
        text: text.to_string(),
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

fn chain(links: usize) -> Expr {
    let mut expr = leaf("1");
    for _ in 0..links {
        expr = link(expr, BinaryOp::Add, leaf("1"));
    }
    expr
}

fn perturbed(depth: usize, odd: usize, op: BinaryOp, right: &str) -> Expr {
    let mut expr = leaf("1");
    for level in 0..depth {
        let (op, right) = if level == odd {
            (op, leaf(right))
        } else {
            (BinaryOp::Add, leaf("1"))
        };
        expr = link(expr, op, right);
    }
    expr
}

const PERTURBATIONS: [(BinaryOp, &str); 3] = [
    (BinaryOp::Sub, "1"),
    (BinaryOp::Add, "2"),
    (BinaryOp::Sub, "2"),
];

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
fn chains_that_differ_only_in_length_are_unequal() {
    for n in 0..6 {
        assert_eq!(chain(n), chain(n), "{n} links");
        assert_ne!(chain(n), chain(n + 1), "{n} links against {}", n + 1);
        assert_ne!(chain(n + 1), chain(n), "{} links against {n}", n + 1);
        assert_ne!(Spine::new(chain(n)), Spine::new(chain(n + 2)));
    }
    assert_ne!(chain(5_000), chain(5_001));
    assert_eq!(chain(5_000), chain(5_000));
}

#[test]
fn a_difference_at_any_level_of_a_chain_is_seen() {
    let depth = 6;
    for odd in 0..depth {
        for (op, right) in PERTURBATIONS {
            let other = perturbed(depth, odd, op, right);
            assert_ne!(other, chain(depth), "level {odd} of {depth}");
            let copy = other.clone();
            assert_eq!(copy, other, "level {odd} of {depth}");
            assert_eq!(format!("{copy:?}"), format!("{other:?}"));
        }
    }

    let mut odd_base = leaf("2");
    for _ in 0..depth {
        odd_base = link(odd_base, BinaryOp::Add, leaf("1"));
    }
    assert_ne!(odd_base, chain(depth));
}

#[test]
fn hashing_a_spine_agrees_with_comparing_it() {
    for depth in 0..8 {
        assert_eq!(chain(depth), chain(depth));
        assert_eq!(hash(&chain(depth)), hash(&chain(depth)), "depth {depth}");
    }

    let depth = 6;
    let base = chain(depth);
    for odd in 0..depth {
        for (op, right) in PERTURBATIONS {
            let other = perturbed(depth, odd, op, right);
            assert_ne!(other, base, "level {odd}");
            assert_ne!(hash(&other), hash(&base), "level {odd}");
        }
    }

    assert_ne!(hash(&chain(3)), hash(&chain(4)));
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

fn perturbed_chain_node(mutate: fn(&mut Join)) -> TableExpr {
    let mut table = join_chain();
    let TableExpr::Join(head) = &mut table else {
        panic!("a join heads the chain")
    };
    let TableExpr::Join(node) = &mut *head.left else {
        panic!("a join sits below the chain head")
    };
    assert!(
        matches!(&*node.left, TableExpr::Join(_)),
        "the perturbed node must hold a link of its own, or it ends the chain"
    );
    mutate(node);
    table
}

type FieldPerturbation = (&'static str, fn(&mut Join));

const NON_SPINE_FIELDS: [FieldPerturbation; 8] = [
    ("join_type", |j| j.join_type = JoinType::Left),
    ("natural", |j| j.natural = !j.natural),
    ("join_hint", |j| j.join_hint = Some(JoinHint::Lookup)),
    ("hint", |j| j.hint = None),
    ("right", |j| {
        j.right = TableExpr::PipeJoinLhsPlaceholder(j.span);
    }),
    ("op_loc", |j| j.op_loc = Span::new(0, 0)),
    ("condition", |j| j.condition = None),
    ("span", |j| j.span = Span::new(0, 0)),
];

#[test]
fn every_non_spine_field_of_a_join_chain_node_is_compared_and_hashed() {
    let base = join_chain();
    for (field, mutate) in NON_SPINE_FIELDS {
        let other = perturbed_chain_node(mutate);
        assert_ne!(
            other, base,
            "two chains differing only in a chain node's `{field}` compare equal"
        );
        assert_ne!(
            hash(&other),
            hash(&base),
            "two chains differing only in a chain node's `{field}` hash alike"
        );
    }
}

#[test]
fn a_deep_chain_hashes_without_overflowing_the_stack() {
    let deep = chain(200_000);
    let mut hasher = DefaultHasher::new();
    deep.hash(&mut hasher);
    assert_ne!(hasher.finish(), 0);
}

#[test]
fn a_deep_join_dump_uses_the_iterative_spine() {
    let sql = format!("select 1 from t{}", ", t".repeat(2_000));
    let stmt = parse(&sql).expect("a join chain parses");

    std::thread::Builder::new()
        .stack_size(128 * 1024)
        .spawn(move || {
            let dump = stmt.debug_string_without_snippets(&sql);
            assert_eq!(
                dump.lines()
                    .filter(|line| line.trim_start().starts_with("Join(COMMA) "))
                    .count(),
                2_000,
            );
        })
        .expect("a small-stack thread starts")
        .join()
        .expect("a deep join dumps on a small stack");
}
