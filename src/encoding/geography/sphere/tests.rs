//! Relations between answers that hold for all shapes. What the shapes themselves are is
//! measured in smallquery's spec cases.

use super::overlay::{
    Boundaries, LineModel, Operation, PolygonModel, Region, Snapping, is_empty, overlay,
};
use super::polygon::{Loop, Polygon};
use super::predicates::sign;
use super::{Point, crossing};

/// Numbers from 0 up to 1 that look random and are the same in each run.
struct Numbers(u64);

impl Numbers {
    fn next(&mut self) -> f64 {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1);
        (self.0 >> 40) as f64 / (1u64 << 24) as f64
    }

    /// A vertex of a coarse grid, so that vertices and edges of two shapes often coincide.
    fn vertex(&mut self) -> Point {
        Point::from_degrees((self.next() * 8.0).floor(), (self.next() * 8.0).floor())
    }

    /// A triangle that is not degenerate, with its interior on the left.
    fn triangle(&mut self) -> Polygon {
        loop {
            let [a, b, c] = [self.vertex(), self.vertex(), self.vertex()];
            if a == b || b == c || c == a {
                continue;
            }
            let vertices = if sign(a, b, c) > 0 {
                vec![a, b, c]
            } else {
                vec![a, c, b]
            };
            return Polygon::from_nested(vec![Loop::new(vertices)]);
        }
    }
}

const BOUNDARIES: Boundaries = Boundaries {
    polygons: PolygonModel::SemiOpen,
    lines: LineModel::Closed,
};

#[test]
fn the_areas_of_a_union_and_an_intersection_add_up() {
    let mut numbers = Numbers(1);
    for _ in 0..500 {
        let [a, b] = [numbers.triangle(), numbers.triangle()];
        let sum = a.area() + b.area();
        let [a, b] = [Region::new(&[], &[], a), Region::new(&[], &[], b)];
        let area = |operation| {
            overlay(operation, &a, &b, BOUNDARIES, Snapping::within(0.0))
                .polygon
                .area()
        };
        let united = area(Operation::Union);
        let common = area(Operation::Intersection);
        let different = area(Operation::SymmetricDifference);
        assert!((united + common - sum).abs() < 1e-13);
        assert!((united - common - different).abs() < 1e-13);
    }
}

#[test]
fn whether_an_answer_is_empty_agrees_with_the_answer() {
    let mut numbers = Numbers(2);
    for _ in 0..500 {
        let line = vec![numbers.vertex(), numbers.vertex(), numbers.vertex()];
        let a = Region::new(&[numbers.vertex()], &[line], numbers.triangle());
        let b = Region::new(&[numbers.vertex()], &[], numbers.triangle());
        for operation in [
            Operation::Intersection,
            Operation::Difference,
            Operation::SymmetricDifference,
        ] {
            let answer = overlay(operation, &a, &b, BOUNDARIES, Snapping::within(0.0));
            let has_nothing =
                answer.points.is_empty() && answer.lines.is_empty() && answer.polygon.is_empty();
            assert_eq!(is_empty(operation, &a, &b, BOUNDARIES), has_nothing);
        }
    }
}

#[test]
fn the_side_of_a_line_is_never_undecided_for_three_different_points() {
    let points = [0.0, 1e-15, 1.0, 1.0 + 1e-15, 2.0, 90.0, 180.0]
        .map(|longitude| Point::from_degrees(longitude, 0.0));
    for a in points {
        for b in points {
            for c in points {
                let side = sign(a, b, c);
                assert_eq!(side == 0, a == b || b == c || c == a);
                assert_eq!(side, sign(b, c, a));
                assert_eq!(side, -sign(c, b, a));
            }
        }
    }
}

#[test]
fn an_intersection_is_the_same_from_all_sides() {
    let mut numbers = Numbers(3);
    let mut crossings = 0;
    for _ in 0..2000 {
        let [a, b, c, d] =
            [(); 4].map(|()| Point::from_degrees(numbers.next() * 1e-3, numbers.next() * 1e-3));
        if crossing::crossing_sign([a, b], [c, d]) <= 0 {
            continue;
        }
        crossings += 1;
        let found = crossing::intersection([a, b], [c, d]);
        assert_eq!(found, crossing::intersection([b, a], [c, d]));
        assert_eq!(found, crossing::intersection([c, d], [b, a]));
    }
    assert!(crossings > 100, "{crossings}");
}
