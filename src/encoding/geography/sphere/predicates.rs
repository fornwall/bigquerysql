// Copyright 2016 Google Inc. All Rights Reserved.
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
//! Which side, which nearer: the signs that every construction on the sphere rests on. Each is
//! exact, and a tie is broken as though the points had been moved by amounts too small to
//! matter (the "simulation of simplicity" of Edelsbrunner and Mücke), so that no three points
//! are on one line and no two at the same distance from a third.

use std::cmp::Ordering;
use std::f64::consts::{FRAC_1_SQRT_2, SQRT_2};

use super::distance::ChordAngle;
use super::exact::{Exact, ExactPoint};
use super::{Point, compare};

/// Half of the distance from 1 to the next double.
const ROUNDING: f64 = f64::EPSILON / 2.0;
const SQRT_3: f64 = 1.732_050_807_568_877_2;
/// The squared chord of 45 degrees, below which sines tell distances apart better than cosines.
const CHORD_OF_45_DEGREES: f64 = 2.0 - SQRT_2;

fn sign_of(ordering: Ordering) -> i32 {
    ordering as i32
}

/// The sign of `value` if it exceeds `error`, otherwise 0.
fn certain_sign(value: f64, error: f64) -> i32 {
    if value > error {
        1
    } else if value < -error {
        -1
    } else {
        0
    }
}

/// 1 if `a`, `b` and `c` are counterclockwise, -1 if they are clockwise, and 0 if two of them
/// are equal.
#[inline]
pub fn sign(a: Point, b: Point, c: Point) -> i32 {
    sign_with_cross(a, b, c, a.cross(b))
}

/// [`sign`] with the vector product of `a` and `b`.
#[inline]
pub fn sign_with_cross(a: Point, b: Point, c: Point, a_cross_b: Point) -> i32 {
    match likely_sign(c, a_cross_b) {
        0 => expensive_sign(a, b, c, true),
        sign => sign,
    }
}

/// [`sign`], or 0 if the plain determinant leaves it open.
#[inline]
pub(super) fn likely_sign(c: Point, a_cross_b: Point) -> i32 {
    certain_sign(a_cross_b.dot(c), 3.6548 * f64::EPSILON)
}

/// [`sign`] for when [`likely_sign`] is 0. Without `perturb` it is also 0 for points on one line.
pub(super) fn expensive_sign(a: Point, b: Point, c: Point, perturb: bool) -> i32 {
    if a == b || b == c || c == a {
        return 0;
    }
    match stable_sign(a, b, c) {
        0 => exact_sign(a, b, c, perturb),
        sign => sign,
    }
}

fn stable_sign(a: Point, b: Point, c: Point) -> i32 {
    const ERROR: f64 = 3.2321 * f64::EPSILON;
    let (ab, bc, ca) = (b - a, c - b, a - c);
    let (ab2, bc2, ca2) = (ab.norm2(), bc.norm2(), ca.norm2());
    let (determinant, error) = if ab2 >= bc2 && ab2 >= ca2 {
        (-ca.cross(bc).dot(c), ERROR * (ca2 * bc2).sqrt())
    } else if bc2 >= ca2 {
        (-ab.cross(ca).dot(a), ERROR * (ab2 * ca2).sqrt())
    } else {
        (-bc.cross(ab).dot(b), ERROR * (bc2 * ab2).sqrt())
    };
    if error < ERROR * f64::MIN_POSITIVE.sqrt() {
        return 0;
    }
    certain_sign(determinant, error)
}

fn exact_sign(a: Point, b: Point, c: Point, perturb: bool) -> i32 {
    let mut points = [a, b, c];
    let mut permutation = 1;
    for (i, j) in [(0, 1), (1, 2), (0, 1)] {
        if points[i] > points[j] {
            points.swap(i, j);
            permutation = -permutation;
        }
    }
    let [a, b, c] = points.map(ExactPoint::from);
    let b_cross_c = b.cross(&c);
    let mut sign = a.dot(&b_cross_c).sign();
    if sign == 0 && perturb {
        sign = perturbed_sign(&a, &b, &c, &b_cross_c);
    }
    permutation * sign
}

fn perturbed_sign(a: &ExactPoint, b: &ExactPoint, c: &ExactPoint, b_cross_c: &ExactPoint) -> i32 {
    let (a, b, c) = (&a.0, &b.0, &c.0);
    let minor = |p: &[Exact; 3], q: &[Exact; 3], i: usize, j: usize| {
        (&(&p[i] * &q[j]) - &(&p[j] * &q[i])).sign()
    };
    let signs: [&dyn Fn() -> i32; 12] = [
        &|| b_cross_c.0[2].sign(),
        &|| b_cross_c.0[1].sign(),
        &|| b_cross_c.0[0].sign(),
        &|| minor(c, a, 0, 1),
        &|| c[0].sign(),
        &|| -c[1].sign(),
        &|| minor(c, a, 2, 0),
        &|| c[2].sign(),
        &|| minor(a, b, 0, 1),
        &|| -b[0].sign(),
        &|| b[1].sign(),
        &|| a[0].sign(),
    ];
    signs
        .iter()
        .map(|sign| sign())
        .find(|&sign| sign != 0)
        .unwrap_or(1)
}

/// Whether the edges from `o` to `a`, `b` and `c` are met in this order when one turns
/// counterclockwise around `o`. True if `b` equals `a` or `c`, false if only `a` equals `c`.
pub fn ordered_ccw(a: Point, b: Point, c: Point, o: Point) -> bool {
    let mut sum = 0;
    if sign(b, o, a) >= 0 {
        sum += 1;
    }
    if sign(c, o, b) >= 0 {
        sum += 1;
    }
    if sign(a, o, c) > 0 {
        sum += 1;
    }
    sum >= 2
}

fn cos_distance(x: Point, y: Point) -> (f64, f64) {
    let cos = x.dot(y);
    (cos, 9.5 * ROUNDING * cos.abs() + 1.5 * ROUNDING)
}

fn sin2_distance(x: Point, y: Point) -> (f64, f64) {
    let normal = (x - y).cross(x + y);
    let sin2 = 0.25 * normal.norm2();
    let error = (21.0 + 4.0 * SQRT_3) * ROUNDING * sin2
        + 32.0 * SQRT_3 * ROUNDING * ROUNDING * sin2.sqrt()
        + 768.0 * ROUNDING * ROUNDING * ROUNDING * ROUNDING;
    (sin2, error)
}

/// -1 if `a` is nearer to `x` than `b` is, 1 if it is farther away, and 0 if they are equal.
pub fn compare_distances(x: Point, a: Point, b: Point) -> i32 {
    let ((cos_a, error_a), (cos_b, error_b)) = (cos_distance(a, x), cos_distance(b, x));
    let sign = -certain_sign(cos_a - cos_b, error_a + error_b);
    if sign != 0 || a == b {
        return sign;
    }
    let by_sine = || {
        let ((sin_a, error_a), (sin_b, error_b)) = (sin2_distance(a, x), sin2_distance(b, x));
        certain_sign(sin_a - sin_b, error_a + error_b)
    };
    let sign = if cos_a > FRAC_1_SQRT_2 {
        by_sine()
    } else if cos_a < -FRAC_1_SQRT_2 {
        -by_sine()
    } else {
        0
    };
    if sign != 0 {
        return sign;
    }
    let [ex, ea, eb] = [x, a, b].map(ExactPoint::from);
    let (cos_a, cos_b) = (ex.dot(&ea), ex.dot(&eb));
    let sign = if cos_a.sign() == cos_b.sign() {
        let a_term = &cos_a.square() * &eb.norm2();
        let b_term = &cos_b.square() * &ea.norm2();
        cos_a.sign() * (&b_term - &a_term).sign()
    } else if cos_a.sign() > cos_b.sign() {
        -1
    } else {
        1
    };
    if sign != 0 {
        return sign;
    }
    -sign_of(compare(&a, &b))
}

/// The sign of the distance between `x` and `y` minus `radius`.
pub fn compare_distance(x: Point, y: Point, radius: ChordAngle) -> i32 {
    let r2 = radius.length2();
    let sign = likely_compare_cos_distance(x, y, r2);
    if sign != 0 {
        return sign;
    }
    if r2 == 0.0 && x == y {
        return 0;
    }
    if r2 < CHORD_OF_45_DEGREES {
        let sign = likely_compare_sin2_distance(x, y, r2);
        if sign != 0 {
            return sign;
        }
    }
    exact_compare_distance(&x.into(), &y.into(), &r2.into())
}

fn likely_compare_cos_distance(x: Point, y: Point, r2: f64) -> i32 {
    let (cos, error) = cos_distance(x, y);
    let cos_r = 1.0 - 0.5 * r2;
    -certain_sign(cos - cos_r, error + 2.0 * ROUNDING * cos_r)
}

fn likely_compare_sin2_distance(x: Point, y: Point, r2: f64) -> i32 {
    let (sin2, error) = sin2_distance(x, y);
    let sin2_r = r2 * (1.0 - 0.25 * r2);
    certain_sign(sin2 - sin2_r, error + 3.0 * ROUNDING * sin2_r)
}

fn likely_compare_distance(x: Point, y: Point, r2: f64) -> i32 {
    match likely_compare_cos_distance(x, y, r2) {
        0 if r2 < CHORD_OF_45_DEGREES => likely_compare_sin2_distance(x, y, r2),
        sign => sign,
    }
}

/// The cosine of the angle whose squared chord is `r2`.
fn exact_cos(r2: &Exact) -> Exact {
    &Exact::from(1.0) - &(&Exact::from(0.5) * r2)
}

/// The squared sine of the angle whose squared chord is `r2`.
fn exact_sin2(r2: &Exact) -> Exact {
    r2 * &(&Exact::from(1.0) - &(&Exact::from(0.25) * r2))
}

fn exact_compare_distance(x: &ExactPoint, y: &ExactPoint, r2: &Exact) -> i32 {
    let (cos, cos_r) = (x.dot(y), exact_cos(r2));
    if cos.sign() != cos_r.sign() {
        return if cos.sign() > cos_r.sign() { -1 } else { 1 };
    }
    let limit = &(&cos_r.square() * &x.norm2()) * &y.norm2();
    cos.sign() * (&limit - &cos.square()).sign()
}

/// The nearer end of the edge to `x`, and the square of its distance.
fn closest_end(x: Point, [a, b]: [Point; 2]) -> (Point, f64) {
    let (to_a, to_b) = ((a - x).norm2(), (b - x).norm2());
    if to_a < to_b || (to_a == to_b && a < b) {
        (a, to_a)
    } else {
        (b, to_b)
    }
}

fn likely_compare_line_distance(x: Point, edge: [Point; 2], r2: f64, n: Point) -> i32 {
    if r2 >= 2.0 {
        return -1;
    }
    let n2 = n.norm2();
    let n1 = n2.sqrt();
    if r2 < CHORD_OF_45_DEGREES {
        let limit = n2 * r2 * (1.0 - 0.25 * r2);
        let limit_error = 6.0 * ROUNDING * limit + 8.0 * ROUNDING * limit;
        let (end, end2) = closest_end(x, edge);
        let distance = (x - end).dot(n);
        let distance2 = distance * distance;
        let c = ((3.5 + 2.0 * SQRT_3) * n1 + 32.0 * SQRT_3 * ROUNDING) * ROUNDING * end2.sqrt();
        let error = 4.0 * ROUNDING * distance2 + (2.0 * distance.abs() + c) * c;
        return certain_sign(distance2 - limit, error + limit_error);
    }
    let cos_r = 1.0 - 0.5 * r2;
    let limit = n2 * cos_r * cos_r;
    let limit_error = 7.0 * ROUNDING * limit + 8.0 * ROUNDING * limit;
    let m2 = x.cross(n).norm2();
    let m1 = m2.sqrt();
    let m1_error = ((1.0 + 8.0 / SQRT_3) * n1 + 32.0 * SQRT_3 * ROUNDING) * ROUNDING;
    let m2_error = 3.0 * ROUNDING * m2 + (2.0 * m1 + m1_error) * m1_error;
    -certain_sign(m2 - limit, m2_error + limit_error)
}

fn likely_compare_edge_distance(x: Point, [a, b]: [Point; 2], r2: f64) -> i32 {
    let n = (a - b).cross(a + b);
    let m = n.cross(x);
    let (a_direction, b_direction) = (a - x, b - x);
    let (a_sign, b_sign) = (a_direction.dot(m), b_direction.dot(m));
    let n_error = ((3.5 + 8.0 / SQRT_3) * n.norm() + 32.0 * SQRT_3 * ROUNDING) * ROUNDING;
    let a_error = n_error * a_direction.norm();
    let b_error = n_error * b_direction.norm();
    let ends = || likely_compare_distance(x, a, r2).min(likely_compare_distance(x, b, r2));
    if a_sign < a_error && b_sign > -b_error {
        let line = likely_compare_line_distance(x, [a, b], r2, n);
        // Whether the nearest point of the line is on the edge may be uncertain.
        if (a_sign > -a_error || b_sign < b_error) && ends() != line {
            return 0;
        }
        return line;
    }
    ends()
}

/// The sign of the distance between `x` and the edge from `a` to `b`, minus `radius`.
pub fn compare_edge_distance(x: Point, [a, b]: [Point; 2], radius: ChordAngle) -> i32 {
    let r2 = radius.length2();
    let sign = likely_compare_edge_distance(x, [a, b], r2);
    if sign != 0 {
        return sign;
    }
    if a == b {
        return compare_distance(x, a, radius);
    }
    let line_is_nearer = a != -x
        && b != -x
        && compare_edge_directions([a, b], [a, x]) > 0
        && compare_edge_directions([a, b], [x, b]) > 0;
    if !line_is_nearer {
        return compare_distance(x, a, radius).min(compare_distance(x, b, radius));
    }
    if r2 >= 2.0 {
        return -1;
    }
    let [x, a, b] = [x, a, b].map(ExactPoint::from);
    let n = a.cross(&b);
    let limit = &(&exact_sin2(&r2.into()) * &x.norm2()) * &n.norm2();
    (&x.dot(&n).square() - &limit).sign()
}

/// 1 if the two edges point the same way, -1 if they point opposite ways, and 0 if they are at a
/// right angle or one of them is a single point.
pub(super) fn compare_edge_directions([a0, a1]: [Point; 2], [b0, b1]: [Point; 2]) -> i32 {
    let na = (a0 - a1).cross(a0 + a1);
    let nb = (b0 - b1).cross(b0 + b1);
    let (na_length, nb_length) = (na.norm(), nb.norm());
    let error = ((5.0 + 4.0 * SQRT_3) * na_length * nb_length
        + 32.0 * SQRT_3 * ROUNDING * (na_length + nb_length))
        * ROUNDING;
    let sign = certain_sign(na.dot(nb), error);
    if sign != 0 || a0 == a1 || b0 == b1 {
        return sign;
    }
    let [a0, a1, b0, b1] = [a0, a1, b0, b1].map(ExactPoint::from);
    a0.cross(&a1).dot(&b0.cross(&b1)).sign()
}

/// 1 if the center of the circle through `a`, `b` and `c` is to the left of the line of the edge
/// `x`, -1 if it is to the right, and 0 if two of the points are equal.
pub(super) fn edge_circumcenter_sign([x0, x1]: [Point; 2], [a, b, c]: [Point; 3]) -> i32 {
    let abc_sign = sign(a, b, c);
    let (center, center_error) = circumcenter(a, b, c);
    let n = (x0 - x1).cross(x0 + x1);
    let (center_length, n_length) = (center.norm(), n.norm());
    let n_error = ((1.0 + 2.0 * SQRT_3) * n_length + 32.0 * SQRT_3 * ROUNDING) * ROUNDING;
    let error = (3.0 * ROUNDING * n_length + n_error) * center_length + center_error * n_length;
    let likely = certain_sign(f64::from(abc_sign) * n.dot(center), error);
    if likely != 0 {
        return likely;
    }
    if x0 == x1 || a == b || b == c || c == a {
        return 0;
    }
    let [ex0, ex1, ea, eb, ec] = [x0, x1, a, b, c].map(ExactPoint::from);
    let exact = exact_edge_circumcenter_sign([&ex0, &ex1], [&ea, &eb, &ec], abc_sign);
    if exact != 0 {
        return exact;
    }
    let mut points = [a, b, c];
    for (i, j) in [(0, 1), (1, 2), (0, 1)] {
        if points[j] < points[i] {
            points.swap(i, j);
        }
    }
    let line = x0.cross(x1);
    points
        .into_iter()
        .map(|point| match likely_sign(point, line) {
            0 => expensive_sign(x0, x1, point, false),
            sign => sign,
        })
        .find(|&sign| sign != 0)
        .unwrap_or(0)
}

fn circumcenter(a: Point, b: Point, c: Point) -> (Point, f64) {
    let (ab, bc) = (a - b, b - c);
    let (ab_sum, bc_sum) = (a + b, b + c);
    let (nab, nbc) = (ab.cross(ab_sum), bc.cross(bc_sum));
    let (nab_length, nbc_length) = (nab.norm(), nbc.norm());
    let error = ((16.0 + 24.0 * SQRT_3) * ROUNDING + 8.0 * ROUNDING * (ab.norm() + bc.norm()))
        * nab_length
        * nbc_length
        + 128.0 * SQRT_3 * ROUNDING * ROUNDING * (nab_length + nbc_length)
        + 3.0 * 4096.0 * ROUNDING * ROUNDING * ROUNDING * ROUNDING;
    (nab.cross(ab_sum).cross(nbc.cross(bc_sum)), error)
}

fn exact_edge_circumcenter_sign(
    [x0, x1]: [&ExactPoint; 2],
    [a, b, c]: [&ExactPoint; 3],
    abc_sign: i32,
) -> i32 {
    let n = x0.cross(x1);
    if n.is_zero() {
        return 0;
    }
    let dab = n.dot(&a.cross(b));
    let dbc = n.dot(&b.cross(c));
    let dca = n.dot(&c.cross(a));
    let abc2 = &a.norm2() * &dbc.square();
    let bca2 = &b.norm2() * &dca.square();
    let cab2 = &c.norm2() * &dab.square();
    // The sign of |c|·dab + |a|·dbc + |b|·dca, found by squaring twice.
    let mut left2 = (dab.sign() + dbc.sign()).signum();
    if left2 == 0 && dab.sign() != 0 {
        left2 = (&cab2 - &abc2).sign() * dab.sign();
    }
    let mut result = (left2 + dca.sign()).signum();
    if result == 0 && left2 != 0 {
        let left4 = dab.sign() * dbc.sign();
        let right4 = &(&bca2 - &cab2) - &abc2;
        result = (left4 - right4.sign()).signum();
        if result == 0 && left4 != 0 {
            let product = &(&Exact::from(4.0) * &abc2) * &cab2;
            result = (&product - &right4.square()).sign() * left4;
        }
        result *= left2;
    }
    abc_sign * result
}

/// Which of two sites near an edge the other keeps from ever being the nearest one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Excluded {
    First,
    Second,
    Neither,
}

/// Which of `a` and `b`, both within `radius` of the edge `x` and `a` nearer to its start, is
/// nowhere on the edge both within `radius` and nearer than the other.
pub(super) fn voronoi_site_exclusion(
    a: Point,
    b: Point,
    [x0, x1]: [Point; 2],
    radius: ChordAngle,
) -> Excluded {
    if compare_distances(x1, a, b) < 0 {
        return Excluded::Second;
    }
    let r2 = radius.length2();
    likely_voronoi_site_exclusion(a, b, [x0, x1], r2)
        .unwrap_or_else(|| exact_voronoi_site_exclusion([a, b, x0, x1], r2))
}

fn likely_voronoi_site_exclusion(
    a: Point,
    b: Point,
    [x0, x1]: [Point; 2],
    r2: f64,
) -> Option<Excluded> {
    let n = (x0 - x1).cross(x0 + x1);
    let n2 = n.norm2();
    let n1 = n2.sqrt();
    let line_error = ((3.5 + 2.0 * SQRT_3) * n1 + 32.0 * SQRT_3 * ROUNDING) * ROUNDING;
    let cos_r = 1.0 - 0.5 * r2;
    let n2_sin2_r = n2 * (r2 * (1.0 - 0.25 * r2));
    // The distance from the line, and the half length of what the circle cuts out of the line.
    let half_length = |site: Point| {
        let (end, end2) = closest_end(site, [x0, x1]);
        let distance = (site - end).dot(n);
        let distance2 = distance * distance;
        let distance_error = line_error * end2.sqrt();
        let half2 = n2_sin2_r - distance2;
        let half2_error = 12.0 * ROUNDING * distance2
            + (2.0 * distance.abs() + distance_error) * distance_error
            + 6.0 * ROUNDING * n2_sin2_r;
        let least = half2 - half2_error;
        if least < 0.0 {
            return None;
        }
        let half = half2.sqrt();
        let error = 1.5 * ROUNDING * half + 0.5 * half2_error / least.sqrt();
        Some((distance, distance_error, half, error))
    };
    let (a_line, a_line_error, a_half, a_half_error) = half_length(a)?;
    let (b_line, b_line_error, b_half, b_half_error) = half_length(b)?;
    let left = cos_r * (b_half - a_half);
    let left_error = cos_r * (a_half_error + b_half_error) + 3.0 * ROUNDING * left.abs();
    let a_cross_b = (a - b).cross(a + b);
    let length = a_cross_b.norm();
    let sin_d = 0.5 * a_cross_b.dot(n);
    let sin_d_error = (4.0 * ROUNDING + (2.5 + 2.0 * SQRT_3) * ROUNDING) * length * n1
        + 16.0 * SQRT_3 * ROUNDING * ROUNDING * (length + n1);
    let result = left.abs() - sin_d;
    let result_error = left_error + sin_d_error;
    if result < -result_error {
        return Some(Excluded::Neither);
    }
    if sin_d < -sin_d_error {
        let right_angle = ChordAngle::RIGHT.length2();
        let a_sign = likely_compare_cos_distance(a, x0, right_angle);
        let b_sign = likely_compare_cos_distance(b, x1, right_angle);
        return match (a_sign, b_sign) {
            (-1, -1) => Some(Excluded::Neither),
            (1, _) => Some(Excluded::First),
            (_, 1) => Some(Excluded::Second),
            _ => None,
        };
    }
    if sin_d <= sin_d_error {
        return None;
    }
    let cos_d = a.dot(b) * n2 - a_line * b_line;
    let cos_d_error = (13.0 * ROUNDING * a_line.abs() + a_line_error) * b_line.abs()
        + (a_line.abs() + a_line_error) * b_line_error
        + 16.0 * ROUNDING * n2;
    if cos_d <= -cos_d_error {
        return Some(Excluded::Neither);
    }
    if cos_d < cos_d_error || result <= result_error {
        return None;
    }
    Some(if left > 0.0 {
        Excluded::First
    } else {
        Excluded::Second
    })
}

fn exact_voronoi_site_exclusion(points: [Point; 4], r2: f64) -> Excluded {
    let b_is_less = points[0] > points[1];
    let [a, b, x0, x1] = points.map(ExactPoint::from);
    let r2 = Exact::from(r2);
    let n = x0.cross(&x1);
    let right2 = a.cross(&b).dot(&n);
    if right2.sign() < 0 {
        let right_angle = Exact::from(ChordAngle::RIGHT.length2());
        let a_sign = exact_compare_distance(&a, &x0, &right_angle);
        let b_sign = exact_compare_distance(&b, &x1, &right_angle);
        return if a_sign < 0 && b_sign < 0 {
            Excluded::Neither
        } else if a_sign > 0 {
            Excluded::First
        } else {
            Excluded::Second
        };
    }
    let n2 = n.norm2();
    let (a_line, b_line) = (a.dot(&n), b.dot(&n));
    let cos_d = &(&a.dot(&b) * &n2) - &(&a_line * &b_line);
    if cos_d.sign() < 0 {
        return Excluded::Neither;
    }
    let (a2, b2) = (a.norm2(), b.norm2());
    let n2_sin2_r = &exact_sin2(&r2) * &n2;
    let sa2 = &b2 * &(&(&n2_sin2_r * &a2) - &a_line.square());
    let sb2 = &a2 * &(&(&n2_sin2_r * &b2) - &b_line.square());
    let left2 = (&sb2 - &sa2).sign();
    if left2 == 0 {
        return Excluded::Neither;
    }
    let cos2_r = exact_cos(&r2).square();
    let left3 = &(&cos2_r * &(&sa2 + &sb2)) - &right2.square();
    if left3.sign() < 0 {
        return Excluded::Neither;
    }
    let right4 = &(&(&Exact::from(4.0) * &cos2_r.square()) * &sa2) * &sb2;
    match (&left3.square() - &right4).sign() {
        -1 => Excluded::Neither,
        0 if (left2 > 0) == b_is_less => Excluded::Neither,
        _ if left2 > 0 => Excluded::First,
        _ => Excluded::Second,
    }
}
