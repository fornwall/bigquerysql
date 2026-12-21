use super::nodes::one_of_each_scan;
use super::*;
use std::fmt::Write as _;

pub(super) const DEEP: usize = 100_000;

fn join(left: Scan, right: Scan) -> Scan {
    Scan::Join(Box::new(JoinScan {
        hint_list: Vec::new(),
        left: ScanSpine::new(left),
        right: Box::new(right),
        join_type: JoinType::Inner,
        join_expr: None,
        has_using: false,
        column_list: Vec::new().into(),
    }))
}

fn left_join(input: Scan) -> Scan {
    join(input, Scan::SingleRow)
}

fn array(input: Scan) -> Scan {
    Scan::Array(Box::new(ArrayScan {
        hint_list: Vec::new(),
        input: Some(ScanSpine::new(input)),
        array_expr_list: Vec::new(),
        element_column_list: Vec::new(),
        array_offset_column: None,
        join_expr: None,
        is_outer: false,
        column_list: Vec::new(),
    }))
}

fn set_operation(input: Scan) -> Scan {
    let item = |scan| SetOperationItem {
        scan: ScanSpine::new(scan),
        output_column_list: Vec::new(),
    };
    Scan::SetOperation(SetOperationScan {
        hint_list: Vec::new(),
        op_type: SetOperationType::UnionAll,
        column_match_mode: SetOperationColumnMatchMode::ByPosition,
        column_propagation_mode: SetOperationColumnPropagationMode::Strict,
        input_item_list: vec![item(input), item(Scan::SingleRow)],
        column_list: Vec::new(),
    })
}

fn filter_by_subquery(subquery: Scan) -> Scan {
    Scan::Filter(Box::new(FilterScan {
        input: ScanSpine::new(Scan::SingleRow),
        predicate: Expr::SubqueryExpr(Box::new(SubqueryExpr {
            hint_list: Vec::new(),
            subquery_type: SubqueryType::Exists,
            parameter_list: Vec::new(),
            in_expr: None,
            in_collation: Collation::default(),
            subquery: Box::new(subquery),
            ty: Type::Bool,
        })),
        column_list: Vec::new(),
    }))
}

fn chain(level: impl Fn(Scan) -> Scan, base: Scan, depth: usize) -> Scan {
    (0..depth).fold(base, |scan, _| level(scan))
}

pub(super) fn deep_chain(depth: usize) -> Scan {
    chain(left_join, Scan::SingleRow, depth)
}

#[test]
fn chains_in_every_position_clone_compare_and_drop() {
    type Build = fn(usize) -> Scan;
    let kinds: [(&str, Build); 6] = [
        ("join", deep_chain),
        ("right operand", |depth| {
            join(Scan::SingleRow, deep_chain(depth))
        }),
        ("array", |depth| chain(array, Scan::SingleRow, depth)),
        ("set operation", |depth| {
            chain(set_operation, Scan::SingleRow, depth)
        }),
        ("join over an array", |depth| {
            left_join(chain(array, Scan::SingleRow, depth))
        }),
        ("array over a join", |depth| array(deep_chain(depth))),
    ];
    for (name, build) in kinds {
        let scan = build(DEEP);
        assert!(scan == scan.clone(), "{name}: a clone differs");
        assert!(scan != build(DEEP - 1), "{name}: two depths compare equal");
    }
    let other_base = array(Scan::SingleRow);
    let other_base = chain(left_join, other_base, DEEP);
    assert!(other_base != deep_chain(DEEP), "two bases compare equal");

    drop(chain(
        |input| join(Scan::SingleRow, input),
        Scan::SingleRow,
        DEEP,
    ));
    drop(left_join(chain(filter_by_subquery, Scan::SingleRow, DEEP)));
}

/// The scan with another input in place of the one that continues its chain.
fn with_spine_child(scan: &Scan, input: Scan) -> Scan {
    let mut scan = scan.clone();
    let child = scan.spine_child().map(std::ptr::from_ref);
    let mut nodes = vec![NodeMut::Scan(&mut scan)];
    while let Some(node) = nodes.pop() {
        match node {
            NodeMut::Scan(scan) if Some(std::ptr::from_ref(&*scan)) == child => {
                *scan = input;
                break;
            }
            node => node.children(&mut nodes),
        }
    }
    scan
}

#[test]
fn chains_of_every_kind_clone_compare_render_and_drop_on_a_small_stack() {
    struct Length(usize);

    impl std::fmt::Write for Length {
        fn write_str(&mut self, s: &str) -> std::fmt::Result {
            self.0 += s.len();
            Ok(())
        }
    }

    let (depth, pretty_depth) = (2_000, 300);
    let mut trees = vec![
        (deep_chain(depth), depth),
        (join(Scan::SingleRow, deep_chain(depth)), depth),
        (deep_chain(pretty_depth), pretty_depth),
        (
            join(Scan::SingleRow, deep_chain(pretty_depth)),
            pretty_depth,
        ),
    ];
    for level in one_of_each_scan(|scan| scan.spine_child().is_some()) {
        let level = with_spine_child(&level, Scan::SingleRow);
        let nest = |input| with_spine_child(&level, input);
        trees.push((chain(nest, Scan::SingleRow, depth), depth));
    }
    let run = move || {
        for (scan, depth) in trees {
            let copy = scan.clone();
            assert!(scan == copy, "a clone differs");
            let mut length = Length(0);
            if depth == pretty_depth {
                write!(length, "{scan:#?}").unwrap();
            } else {
                write!(length, "{scan:?}").unwrap();
            }
            assert!(length.0 > depth * 20, "the text is cut short");
        }
    };
    let thread = std::thread::Builder::new().stack_size(128 * 1024);
    let thread = thread.spawn(run).expect("spawn");
    thread.join().expect("a deep chain overflowed the stack");
}
