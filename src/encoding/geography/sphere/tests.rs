//! Relations between answers that hold for all shapes. What the shapes themselves are is
//! measured in smallquery's spec cases.

use super::overlay::{
    Boundaries, LineModel, Operation, PolygonModel, Region, Snapping, is_empty, overlay,
};
use super::polygon::{Loop, Polygon};
use super::predicates::sign;
use super::tree::Bounds;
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
            overlay(
                operation,
                &a,
                &b,
                BOUNDARIES,
                Snapping::within(0.0),
                &|_| true,
            )
            .unwrap()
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
            let answer = overlay(
                operation,
                &a,
                &b,
                BOUNDARIES,
                Snapping::within(0.0),
                &|_| true,
            );
            let answer = answer.unwrap();
            let has_nothing =
                answer.points.is_empty() && answer.lines.is_empty() && answer.polygon.is_empty();
            assert_eq!(
                is_empty(operation, &a, &b, BOUNDARIES, &|_| true),
                Ok(has_nothing)
            );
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

/// A loop of `count` vertices around a place, with a coast that is rough.
fn island(numbers: &mut Numbers, center: [f64; 2], radius: f64, count: usize) -> Loop {
    let vertices = (0..count).map(|at| {
        let angle = at as f64 / count as f64 * std::f64::consts::TAU;
        let radius = radius * (0.7 + 10.0 / count as f64 * numbers.next());
        Point::from_degrees(
            center[0] + radius * angle.cos(),
            center[1] + radius * angle.sin(),
        )
    });
    Loop::new(vertices.collect())
}

#[test]
fn a_region_contains_what_its_polygon_does() {
    let mut numbers = Numbers(4);
    let mut inside = 0;
    for round in 0..400 {
        let polygon = match round % 4 {
            0 => numbers.triangle(),
            1 => Polygon::from_nested(vec![island(&mut numbers, [4.0, 4.0], 4.0, 50)]),
            2 => Polygon::from_nested(vec![
                island(&mut numbers, [4.0, 4.0], 4.0, 50),
                island(&mut numbers, [4.0, 4.0], 2.0, 30),
                island(&mut numbers, [15.0, 4.0], 4.0, 20),
            ]),
            // All but an island, and what is around a pole.
            _ if round % 8 == 3 => {
                Polygon::from_parts(vec![island(&mut numbers, [4.0, 4.0], 4.0, 50).inverted()])
            }
            _ => Polygon::from_oriented(vec![Loop::new(
                (0..12)
                    .map(|at| Point::from_degrees(f64::from(at) * 30.0, 70.0 + numbers.next()))
                    .collect(),
            )]),
        };
        let line = vec![numbers.vertex(), numbers.vertex()];
        let region = Region::new(&[numbers.vertex()], &[line], polygon.clone());
        let vertices: Vec<Point> = region.edges().iter().map(|edge| edge[0]).collect();
        let everywhere = (0..60).map(|_| {
            Point::from_degrees(
                numbers.next() * 360.0 - 180.0,
                numbers.next() * 180.0 - 90.0,
            )
        });
        let everywhere: Vec<Point> = everywhere.collect();
        let near = (0..60).map(|_| numbers.vertex());
        for point in near.chain(everywhere).chain(vertices.clone()).chain([
            super::polygon::ORIGIN,
            -super::polygon::ORIGIN,
            -vertices[0],
        ]) {
            let contained = polygon.contains(point);
            assert_eq!(region.contains(point), contained, "{point:?} {polygon:?}");
            let is_near = region.bounds().intersects(&Bounds::of_edge([point; 2]));
            assert!(is_near || !contained, "{point:?} {polygon:?}");
            inside += usize::from(contained);
        }
    }
    assert!(inside > 5000, "{inside}");
}

#[test]
fn a_point_is_compared_with_few_edges_of_a_polygon() {
    let mut numbers = Numbers(5);
    let polygon = Polygon::from_nested(vec![island(&mut numbers, [10.0, 50.0], 8.0, 10_000)]);
    let region = Region::new(&[], &[], polygon);
    region.bounds();
    let before = super::steps_done();
    let mut inside = 0;
    for _ in 0..1000 {
        let point = Point::from_degrees(numbers.next() * 20.0, 40.0 + numbers.next() * 20.0);
        inside += u64::from(region.contains(point));
    }
    let steps = super::steps_done() - before;
    assert!((200..800).contains(&inside), "{inside}");
    assert!(steps < 100 * 1000, "{steps}");
}

/// The ring around a square, as seen from its middle.
fn square(longitude: f64, latitude: f64, half: f64) -> Loop {
    let corner = |x: f64, y: f64| Point::from_degrees(longitude + x * half, latitude + y * half);
    let corners = [(-1.0, -1.0), (1.0, -1.0), (1.0, 1.0), (-1.0, 1.0)];
    Loop::new(corners.map(|(x, y)| corner(x, y)).to_vec())
}

#[test]
fn many_loops_nest_as_they_contain_each_other() {
    let mut loops = Vec::new();
    for x in [10.0, 20.0, 30.0] {
        for y in [30.0, 40.0, 50.0] {
            // The last one of the smaller squares shares a corner with the one around it.
            loops.extend([
                square(x + 1.0, y, 0.5),
                square(x, y, 3.0),
                square(x + 1.0, y, 0.2),
                square(x - 1.0, y, 0.5),
                square(x + 2.0, y + 2.0, 1.0),
            ]);
        }
    }
    let depths = loops.iter().map(|inner| {
        let around = loops.iter().filter(|outer| outer.contains_nested(inner));
        around.count() as u32 - 1
    });
    let depths: Vec<u32> = depths.collect();
    let polygon = Polygon::from_nested(loops.clone());
    assert_eq!(polygon.loops().len(), loops.len());
    assert_eq!(depths.iter().max(), Some(&2));
    for nested in polygon.loops() {
        let at = loops
            .iter()
            .position(|each| each.vertices() == nested.vertices());
        assert_eq!(at.map(|at| depths[at]), Some(nested.depth()));
    }
}

#[test]
fn a_loop_is_nested_without_a_look_at_all_the_others() {
    const HOLES: u32 = 2000;

    let mut loops: Vec<Loop> = (0..HOLES)
        .map(|at| {
            square(
                f64::from(at % 50) * 0.1 - 2.5,
                f64::from(at / 50) * 0.1 - 2.0,
                0.02,
            )
        })
        .collect();
    let around = (0..HOLES).map(|at| {
        let angle = f64::from(at) / f64::from(HOLES) * std::f64::consts::TAU;
        Point::from_degrees(5.0 * angle.cos(), 5.0 * angle.sin())
    });
    loops.push(Loop::new(around.collect()));
    let before = super::steps_done();
    let polygon = Polygon::from_nested(loops);
    let steps = super::steps_done() - before;
    assert!(polygon.loops()[1..].iter().all(|hole| hole.depth() == 1));
    assert!(steps < 200 * u64::from(HOLES), "{steps} steps");
}
