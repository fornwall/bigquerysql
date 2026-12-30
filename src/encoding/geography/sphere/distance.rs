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
//! Distances between points and edges.

use super::crossing::{crossing_sign, intersection, robust_cross};
use super::predicates::{sign, sign_with_cross};
use super::{Edge, Point, count_step};

/// An angle between 0 and π held as the square of the chord, which is cheap to find from two
/// points and exact for small angles.
#[derive(Debug, Clone, Copy, PartialEq, PartialOrd)]
pub struct ChordAngle(f64);

impl ChordAngle {
    /// No angle at all.
    pub const ZERO: ChordAngle = ChordAngle(0.0);
    /// A right angle.
    pub const RIGHT: ChordAngle = ChordAngle(2.0);
    /// The angle between antipodal points.
    pub const STRAIGHT: ChordAngle = ChordAngle(4.0);
    /// Less than every angle.
    pub const NEGATIVE: ChordAngle = ChordAngle(-1.0);
    /// Larger than every angle.
    pub const INFINITY: ChordAngle = ChordAngle(f64::INFINITY);

    /// The angle between two points.
    #[inline]
    pub fn between(a: Point, b: Point) -> ChordAngle {
        ChordAngle((a - b).norm2().min(4.0))
    }

    /// The angle whose chord has a length with the square `length2`.
    pub fn from_length2(length2: f64) -> ChordAngle {
        ChordAngle(length2.min(4.0))
    }

    /// An angle in radians; a negative one gives [`ChordAngle::NEGATIVE`].
    pub fn from_radians(radians: f64) -> ChordAngle {
        if radians < 0.0 {
            return ChordAngle::NEGATIVE;
        }
        if radians == f64::INFINITY {
            return ChordAngle::INFINITY;
        }
        let length = 2.0 * (0.5 * radians.min(std::f64::consts::PI)).sin();
        ChordAngle(length * length)
    }

    /// The angle in radians.
    pub fn radians(self) -> f64 {
        if self.0 < 0.0 || self.0 == f64::INFINITY {
            return self.0;
        }
        2.0 * (0.5 * self.0.sqrt()).asin()
    }

    /// The smaller of two angles.
    #[must_use]
    pub fn min(self, other: ChordAngle) -> ChordAngle {
        ChordAngle(self.0.min(other.0))
    }

    /// The larger of two angles.
    #[must_use]
    pub fn max(self, other: ChordAngle) -> ChordAngle {
        ChordAngle(self.0.max(other.0))
    }

    /// The square of the length of the chord.
    #[inline]
    pub fn length2(self) -> f64 {
        self.0
    }

    /// The next larger angle.
    #[must_use]
    pub fn successor(self) -> ChordAngle {
        if self.0 >= 4.0 {
            return ChordAngle::INFINITY;
        }
        if self.0 < 0.0 {
            return ChordAngle::ZERO;
        }
        ChordAngle(self.0.next_up())
    }

    /// This angle with its squared chord enlarged by `error`.
    #[must_use]
    pub fn plus_error(self, error: f64) -> ChordAngle {
        if self.0 < 0.0 || self.0 == f64::INFINITY {
            return self;
        }
        ChordAngle((self.0 + error).clamp(0.0, 4.0))
    }

    /// The error of [`ChordAngle::between`].
    pub fn point_error(self) -> f64 {
        4.5 * f64::EPSILON * self.0 + 16.0 * f64::EPSILON * f64::EPSILON
    }

    /// The error of [`ChordAngle::from_radians`].
    pub fn radians_error(self) -> f64 {
        1.5 * f64::EPSILON * self.0
    }

    /// The error of [`update_min_distance`].
    pub fn edge_error(self) -> f64 {
        let interior = if self >= ChordAngle::RIGHT {
            0.0
        } else {
            let sqrt_3 = 3f64.sqrt();
            let b = (0.5 * self.0).min(1.0);
            let a = (b * (2.0 - b)).sqrt();
            ((2.5 + 2.0 * sqrt_3 + 8.5 * a) * a
                + (2.0 + 2.0 * sqrt_3 / 3.0 + 6.5 * (1.0 - b)) * b
                + (23.0 + 16.0 / sqrt_3) * f64::EPSILON)
                * f64::EPSILON
        };
        interior.max(self.point_error())
    }

    /// The square of the sine.
    pub fn sin2(self) -> f64 {
        self.0 * (1.0 - 0.25 * self.0)
    }

    /// The cosine.
    pub fn cos(self) -> f64 {
        1.0 - 0.5 * self.0
    }

    /// The sum of two angles, at most π.
    #[must_use]
    pub fn plus(self, other: ChordAngle) -> ChordAngle {
        if other.0 == 0.0 {
            return self;
        }
        if self.0 + other.0 >= 4.0 {
            return ChordAngle::STRAIGHT;
        }
        let x = self.0 * (1.0 - 0.25 * other.0);
        let y = other.0 * (1.0 - 0.25 * self.0);
        ChordAngle((x + y + 2.0 * (x * y).sqrt()).min(4.0))
    }

    /// The difference of two angles, at least 0.
    #[must_use]
    pub fn minus(self, other: ChordAngle) -> ChordAngle {
        if other.0 == 0.0 {
            return self;
        }
        if self.0 <= other.0 {
            return ChordAngle::ZERO;
        }
        let x = self.0 * (1.0 - 0.25 * other.0);
        let y = other.0 * (1.0 - 0.25 * self.0);
        let c = (x.sqrt() - y.sqrt()).max(0.0);
        ChordAngle(c * c)
    }
}

/// The distance from `x` to what lies between the ends of the edge, if that is nearer than both
/// of them; with `limit`, only if it is also less than that.
fn interior_distance(
    x: Point,
    [a, b]: Edge,
    a_cross_b: impl FnOnce() -> Point,
    (xa2, xb2): (f64, f64),
    limit: Option<ChordAngle>,
) -> Option<ChordAngle> {
    let ab2 = (a - b).norm2();
    let error = 4.75 * f64::EPSILON * (xa2 + xb2 + ab2) + 8.0 * f64::EPSILON * f64::EPSILON;
    if (xa2 - xb2).abs() >= ab2 + error {
        return None;
    }
    let c = a_cross_b();
    let c2 = c.norm2();
    let x_dot_c = x.dot(c);
    let x_dot_c2 = x_dot_c * x_dot_c;
    if limit.is_some_and(|limit| x_dot_c2 > c2 * limit.0) {
        return None;
    }
    let cx = c.cross(x);
    if (a - x).dot(cx) >= 0.0 || (b - x).dot(cx) <= 0.0 {
        return None;
    }
    let qr = 1.0 - (cx.norm2() / c2).sqrt();
    let distance2 = x_dot_c2 / c2 + qr * qr;
    if limit.is_some_and(|limit| distance2 >= limit.0) {
        return None;
    }
    Some(ChordAngle::from_length2(distance2))
}

/// The distance from a point to an edge.
pub fn distance_to_edge(x: Point, edge: Edge) -> ChordAngle {
    distance_with_cross(x, edge, || robust_cross(edge[0], edge[1]))
}

/// [`distance_to_edge`] with the vector product of the ends of the edge.
pub(super) fn distance_with_cross(
    x: Point,
    edge: Edge,
    a_cross_b: impl FnOnce() -> Point,
) -> ChordAngle {
    let ends = ((x - edge[0]).norm2(), (x - edge[1]).norm2());
    interior_distance(x, edge, a_cross_b, ends, None)
        .unwrap_or_else(|| ChordAngle::from_length2(ends.0.min(ends.1)))
}

/// Lowers `least` to the distance from a point to an edge, if that is less, and says whether it
/// was.
pub fn update_min_distance(x: Point, edge: Edge, least: &mut ChordAngle) -> bool {
    count_step();
    let ends = ((x - edge[0]).norm2(), (x - edge[1]).norm2());
    if let Some(distance) = interior_distance(
        x,
        edge,
        || robust_cross(edge[0], edge[1]),
        ends,
        Some(*least),
    ) {
        *least = distance;
        return true;
    }
    let distance2 = ends.0.min(ends.1);
    if distance2 >= least.0 {
        return false;
    }
    *least = ChordAngle::from_length2(distance2);
    true
}

/// Raises `most` to the largest distance from a point to a point of an edge, if that is more,
/// and says whether it was.
pub fn update_max_distance(x: Point, [a, b]: Edge, most: &mut ChordAngle) -> bool {
    let (to_a, to_b) = (ChordAngle::between(x, a), ChordAngle::between(x, b));
    let mut distance = to_a.max(to_b);
    if distance > ChordAngle::RIGHT {
        distance = ChordAngle::STRAIGHT.minus(distance_to_edge(-x, [a, b]));
    }
    let farther = *most < distance;
    if farther {
        *most = distance;
    }
    farther
}

/// The point of an edge nearest to `x`.
pub fn project(x: Point, [a, b]: Edge) -> Point {
    project_with_cross(x, [a, b], robust_cross(a, b))
}

/// [`project`] with the vector product of the ends of the edge.
pub(super) fn project_with_cross(x: Point, [a, b]: Edge, a_cross_b: Point) -> Point {
    if x == a || x == b {
        return x;
    }
    let n = a_cross_b.normalize();
    let p = robust_cross(n, x).cross(n).normalize();
    let pn = p.cross(n);
    if sign_with_cross(p, n, a, pn) > 0 && sign_with_cross(p, n, b, pn) < 0 {
        return p;
    }
    if (x - a).norm2() <= (x - b).norm2() {
        a
    } else {
        b
    }
}

/// Lowers `least` to the distance between two edges, if that is less, and says whether it was.
pub fn update_edge_pair_min_distance(a: Edge, b: Edge, least: &mut ChordAngle) -> bool {
    if *least == ChordAngle::ZERO {
        return false;
    }
    if crossing_sign(a, b) >= 0 {
        *least = ChordAngle::ZERO;
        return true;
    }
    [(a[0], b), (a[1], b), (b[0], a), (b[1], a)]
        .into_iter()
        .fold(false, |lowered, (x, edge)| {
            update_min_distance(x, edge, least) || lowered
        })
}

/// Raises `most` to the largest distance between points of two edges, if that is more, and says
/// whether it was.
pub fn update_edge_pair_max_distance(a: Edge, b: Edge, most: &mut ChordAngle) -> bool {
    if *most == ChordAngle::STRAIGHT {
        return false;
    }
    if crossing_sign(a, [-b[0], -b[1]]) >= 0 {
        *most = ChordAngle::STRAIGHT;
        return true;
    }
    [(a[0], b), (a[1], b), (b[0], a), (b[1], a)]
        .into_iter()
        .fold(false, |raised, (x, edge)| {
            update_max_distance(x, edge, most) || raised
        })
}

/// The points of two edges that are nearest to each other.
pub fn closest_points(a: Edge, b: Edge) -> (Point, Point) {
    if crossing_sign(a, b) > 0 {
        let x = intersection(a, b);
        return (x, x);
    }
    let mut least = distance_to_edge(a[0], b);
    let mut closest = 0;
    for (vertex, (x, edge)) in [(a[1], b), (b[0], a), (b[1], a)].into_iter().enumerate() {
        if update_min_distance(x, edge, &mut least) {
            closest = vertex + 1;
        }
    }
    match closest {
        0 => (a[0], project(a[0], b)),
        1 => (a[1], project(a[1], b)),
        2 => (project(b[0], a), b[0]),
        _ => (project(b[1], a), b[1]),
    }
}

/// The point at the fraction `t` of an edge.
pub fn interpolate([a, b]: Edge, t: f64) -> Point {
    if t == 0.0 {
        a
    } else if t == 1.0 {
        b
    } else {
        point_on_line([a, b], t * a.angle(b))
    }
}

/// The point at a distance in radians from the start of an edge, along its line.
pub fn point_on_line([a, b]: Edge, radians: f64) -> Point {
    let direction = robust_cross(a, b).cross(a).normalize();
    point_on_ray(a, direction, radians)
}

/// The point at a distance in radians from `origin` in a direction at a right angle to it.
pub fn point_on_ray(origin: Point, direction: Point, radians: f64) -> Point {
    (origin * radians.cos() + direction * radians.sin()).normalize()
}

/// The point at a distance from `origin` in a direction at a right angle to it.
pub fn point_on_ray_by_chord(origin: Point, direction: Point, distance: ChordAngle) -> Point {
    (origin * distance.cos() + direction * distance.sin2().sqrt()).normalize()
}

/// Whether every point of the edge `b` is within `tolerance`, in radians, of the edge `a`.
pub(super) fn is_edge_near(a: Edge, b: Edge, tolerance: f64) -> bool {
    let mut a_ortho = robust_cross(a[0], a[1]).normalize();
    let nearest = b.map(|vertex| project_with_cross(vertex, a, a_ortho));
    if sign(a_ortho, nearest[0], nearest[1]) < 0 {
        a_ortho = -a_ortho;
    }
    if b[0].angle(nearest[0]) > tolerance || b[1].angle(nearest[1]) > tolerance {
        return false;
    }
    let b_ortho = robust_cross(b[0], b[1]).normalize();
    let planar_angle = a_ortho.angle(b_ortho);
    if planar_angle <= tolerance {
        return true;
    }
    if planar_angle >= std::f64::consts::FRAC_PI_2 {
        let nearer_to_start = b.map(|vertex| vertex.angle(a[0]) < vertex.angle(a[1]));
        return nearer_to_start[0] == nearer_to_start[1];
    }
    let furthest = b_ortho.cross(robust_cross(a_ortho, b_ortho)).normalize();
    let is_on_b = |x: Point| sign(b_ortho, b[0], x) > 0 && sign(x, b[1], b_ortho) > 0;
    !(is_on_b(furthest) || is_on_b(-furthest))
}
