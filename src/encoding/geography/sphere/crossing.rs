// Copyright 2005 Google Inc. All Rights Reserved.
//
// Licensed under the Apache License, Version 2.0 (the "License");
// you may not use this file except in compliance with the License.
// You may obtain a copy of the License at
//
//     http://www.apache.org/licenses/LICENSE-2.0
//
// Unless required by applicable law or agreed to in writing, software
// distributed under the License is distributed on an "AS IS" BASIS,
// WITHOUT WARRANTIES OR CONDITIONS OF ANY KIND, either express or implied.
// See the License for the specific language governing permissions and
// limitations under the License.
//! Where edges cross.

use super::exact::ExactPoint;
use super::predicates::{expensive_sign, likely_sign, ordered_ccw, sign, sign_with_cross};
use super::{Edge, Point, count_step};

/// Half of the distance from 1 to the next double.
const ROUNDING: f64 = f64::EPSILON / 2.0;
const SQRT_3: f64 = 1.732_050_807_568_877_2;
/// How far [`intersection`] can be from the exact point, in radians.
pub const INTERSECTION_ERROR: f64 = 8.0 * ROUNDING;

/// The vector product of two points, scaled, with a direction that is accurate even where they
/// are nearly equal or antipodal; never zero.
pub fn robust_cross(a: Point, b: Point) -> Point {
    const LEAST: f64 = (32.0 * SQRT_3 * ROUNDING) / (6.0 - (1.0 + 2.0 * SQRT_3));
    let result = (a - b).cross(a + b);
    if result.norm2() >= LEAST * LEAST {
        return result;
    }
    if a == b {
        return a.ortho();
    }
    let exact = ExactPoint::from(a).cross(&b.into());
    if !exact.is_zero() {
        return exact.to_normalizable();
    }
    perturbed_cross(a, b)
}

/// The direction of the vector product of two points on one line through the center, as though
/// they had been moved apart.
fn perturbed_cross(a: Point, b: Point) -> Point {
    fn sorted(a: Point, b: Point) -> Point {
        let (Point([ax, ay, _]), Point([bx, by, bz])) = (a, b);
        if bx != 0.0 || by != 0.0 {
            Point([-by, bx, 0.0])
        } else if bz != 0.0 {
            Point([bz, 0.0, 0.0])
        } else if ax != 0.0 || ay != 0.0 {
            Point([ay, -ax, 0.0])
        } else {
            Point([1.0, 0.0, 0.0])
        }
    }
    let result = if a < b { sorted(a, b) } else { -sorted(b, a) };
    ExactPoint::from(result).to_normalizable()
}

/// Finds where the edges of a chain cross one edge.
#[derive(Debug, Clone)]
pub struct Crosser {
    edge: Edge,
    cross: Point,
    /// The vectors that point away from the edge at its ends, along its line.
    tangents: Option<[Point; 2]>,
    c: Point,
    /// The orientation of the edge's end, start and `c`, or 0 if it is not known yet.
    acb: i32,
}

impl Crosser {
    /// Prepares for the edges of a chain that starts at `c`.
    #[inline]
    pub fn new(edge: Edge, c: Point) -> Crosser {
        let cross = edge[0].cross(edge[1]);
        Crosser {
            edge,
            cross,
            tangents: None,
            c,
            acb: -likely_sign(c, cross),
        }
    }

    /// Starts a new chain at `c`, unless the last one ended there.
    #[inline]
    pub fn move_to(&mut self, c: Point) {
        if self.c != c {
            self.c = c;
            self.acb = -likely_sign(c, self.cross);
        }
    }

    /// 1 if the edge from the end of the chain to `d` crosses the edge at an interior point of
    /// both, 0 if they share a vertex, and -1 otherwise. The chain then ends at `d`.
    #[inline]
    pub fn crossing_sign(&mut self, d: Point) -> i32 {
        count_step();
        let mut bda = likely_sign(d, self.cross);
        if self.acb == -bda && bda != 0 {
            self.c = d;
            self.acb = -bda;
            return -1;
        }
        let result = self.crossing_sign_near(d, &mut bda);
        self.c = d;
        self.acb = -bda;
        result
    }

    fn crossing_sign_near(&mut self, d: Point, bda: &mut i32) -> i32 {
        let ([a, b], c) = (self.edge, self.c);
        let [a_tangent, b_tangent] = *self.tangents.get_or_insert_with(|| {
            let normal = robust_cross(a, b);
            [a.cross(normal), normal.cross(b)]
        });
        let error = (1.5 + 1.0 / SQRT_3) * f64::EPSILON;
        if (c.dot(a_tangent) > error && d.dot(a_tangent) > error)
            || (c.dot(b_tangent) > error && d.dot(b_tangent) > error)
        {
            return -1;
        }
        if a == c || a == d || b == c || b == d {
            return 0;
        }
        if a == b || c == d {
            return -1;
        }
        if self.acb == 0 {
            self.acb = -expensive_sign(a, b, c, true);
        }
        if *bda == 0 {
            *bda = expensive_sign(a, b, d, true);
        }
        if *bda != self.acb {
            return -1;
        }
        let c_cross_d = c.cross(d);
        if -sign_with_cross(c, d, b, c_cross_d) != self.acb
            || sign_with_cross(c, d, a, c_cross_d) != self.acb
        {
            return -1;
        }
        1
    }

    /// Whether the edge from the end of the chain to `d` crosses the edge, where sharing a vertex
    /// counts as a crossing as [`vertex_crossing`] has it. The chain then ends at `d`.
    #[inline]
    pub fn edge_or_vertex_crossing(&mut self, d: Point) -> bool {
        self.signed_edge_or_vertex_crossing(d) != 0
    }

    /// 1 if the edge from the end of the chain to `d` crosses the edge from right to left, -1 if
    /// it does from left to right, and 0 if it does not. The chain then ends at `d`.
    #[inline]
    pub fn signed_edge_or_vertex_crossing(&mut self, d: Point) -> i32 {
        let c = self.c;
        match self.crossing_sign(d) {
            0 => signed_vertex_crossing(self.edge, [c, d]),
            1 => self.acb,
            _ => 0,
        }
    }
}

/// 1 if two edges cross at an interior point of both, 0 if they share a vertex, and -1
/// otherwise.
pub fn crossing_sign(ab: Edge, [c, d]: Edge) -> i32 {
    Crosser::new(ab, c).crossing_sign(d)
}

/// Whether two edges that share a vertex count as crossing there. Along a loop, the crossings
/// counted so tell whether the vertex is inside it.
pub fn vertex_crossing(ab: Edge, cd: Edge) -> bool {
    signed_vertex_crossing(ab, cd) != 0
}

/// [`vertex_crossing`] with the direction of the crossing: 1 from right to left, -1 from left to
/// right.
pub fn signed_vertex_crossing([a, b]: Edge, [c, d]: Edge) -> i32 {
    if a == b || c == d {
        0
    } else if a == c {
        i32::from(b == d || ordered_ccw(a.ortho(), d, b, a))
    } else if b == d {
        i32::from(ordered_ccw(b.ortho(), c, a, b))
    } else if a == d {
        -i32::from(b == c || ordered_ccw(a.ortho(), c, b, a))
    } else if b == c {
        -i32::from(ordered_ccw(b.ortho(), d, a, b))
    } else {
        debug_assert!(false, "the edges share no vertex");
        0
    }
}

/// Whether the angle from `a` over `b` to `c`, of which the left side is inside, holds the
/// vertex `b` itself. Around a vertex shared by several polygons, exactly one of them does.
pub fn angle_contains_vertex(a: Point, b: Point, c: Point) -> bool {
    !ordered_ccw(b.ortho(), c, a, b)
}

/// The point where two edges cross, of which [`crossing_sign`] must be 1.
pub fn intersection([a0, a1]: Edge, [b0, b1]: Edge) -> Point {
    let (a_length, b_length) = ((a1 - a0).norm2(), (b1 - b0).norm2());
    let a_is_less = || {
        let sorted = |x: Point, y: Point| if x >= y { (y, x) } else { (x, y) };
        let ((a0, _), (b0, b1)) = (sorted(a0, a1), sorted(b0, b1));
        a0 < b0 || (a0 == b0 && b0 < b1)
    };
    let stable = if a_length < b_length || (a_length == b_length && a_is_less()) {
        stable_intersection([b0, b1], [a0, a1])
    } else {
        stable_intersection([a0, a1], [b0, b1])
    };
    stable.unwrap_or_else(|| exact_intersection([a0, a1], [b0, b1]))
}

/// The distance of `x` from the line of the edge `a`, scaled by the length of its normal, and
/// the error of that.
fn projection(x: Point, normal: Point, normal_length: f64, [a0, a1]: Edge) -> (f64, f64) {
    let (x0, x1) = (x - a0, x - a1);
    let (distance0, distance1) = (x0.norm2(), x1.norm2());
    let (distance, result) = if distance0 < distance1 || (distance0 == distance1 && x0 < x1) {
        (distance0.sqrt(), x0.dot(normal))
    } else {
        (distance1.sqrt(), x1.dot(normal))
    };
    let error = (((3.5 + 2.0 * SQRT_3) * normal_length + 32.0 * SQRT_3 * ROUNDING) * distance
        + 1.5 * result.abs())
        * ROUNDING;
    (result, error)
}

fn stable_intersection(a: Edge, [b0, b1]: Edge) -> Option<Point> {
    let normal = (a[0] - a[1]).cross(a[0] + a[1]);
    let normal_length = normal.norm();
    let b_length = (b1 - b0).norm();
    let (mut distance0, error0) = projection(b0, normal, normal_length, a);
    let (mut distance1, error1) = projection(b1, normal, normal_length, a);
    if distance0 < distance1 {
        (distance0, distance1) = (-distance0, -distance1);
    }
    let distances = distance0 - distance1;
    let errors = error0 + error1;
    if distances <= errors {
        return None;
    }
    let x = b1 * distance0 - b0 * distance1;
    let error = b_length * (distance0 * error1 - distance1 * error0).abs() / (distances - errors)
        + 2.0 * ROUNDING * distances;
    let length2 = x.norm2();
    if length2 < f64::MIN_POSITIVE {
        return None;
    }
    let length = length2.sqrt();
    if error > (INTERSECTION_ERROR - ROUNDING) * length {
        return None;
    }
    Some(x * (1.0 / length))
}

fn exact_intersection([a0, a1]: Edge, [b0, b1]: Edge) -> Point {
    let a_normal = ExactPoint::from(a0).cross(&a1.into());
    let b_normal = ExactPoint::from(b0).cross(&b1.into());
    let x = a_normal.cross(&b_normal);
    if !x.is_zero() {
        return x.to_normalizable().normalize() * f64::from(sign(a0, a1, b1));
    }
    // The edges are on one line, so one of them starts or ends within the other.
    let rounded = |normal: ExactPoint, a: Point, b: Point| {
        if normal.is_zero() {
            perturbed_cross(a, b)
        } else {
            normal.to_normalizable().normalize()
        }
    };
    let a_normal = rounded(a_normal, a0, a1);
    let b_normal = rounded(b_normal, b0, b1);
    let mut least = Point([10.0, 10.0, 10.0]);
    for (x, on_edge) in [
        (a0, ordered_ccw(b0, a0, b1, b_normal)),
        (a1, ordered_ccw(b0, a1, b1, b_normal)),
        (b0, ordered_ccw(a0, b0, a1, a_normal)),
        (b1, ordered_ccw(a0, b1, a1, a_normal)),
    ] {
        if on_edge && x < least {
            least = x;
        }
    }
    least
}
