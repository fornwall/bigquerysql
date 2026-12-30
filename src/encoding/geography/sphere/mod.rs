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

//! Geometry on the unit sphere, ported from the parts of the S2 library that BigQuery computes
//! GEOGRAPHY values with.
//!
//! The order of the floating-point operations is S2's throughout, as it decides the last digits
//! of what BigQuery prints. S2 decides the sign of an expression with doubles, then with long
//! doubles, then exactly; this port goes from doubles to exact numbers, which gives the same
//! signs.

pub mod angles;
pub mod buffer;
mod builder;
pub mod cell;
pub mod crossing;
pub mod distance;
mod exact;
mod graph;
pub mod limits;
pub mod overlay;
pub mod polygon;
pub mod predicates;
mod simplify;
pub mod tree;
mod winding;

#[cfg(debug_assertions)]
use std::cell::Cell;
use std::hash::{Hash, Hasher};
use std::ops::{Add, Mul, Neg, Sub};

/// How far a double is from the number it is the nearest one to, relative to that number.
const ROUNDING: f64 = f64::EPSILON / 2.0;

#[cfg(debug_assertions)]
thread_local! {
    static STEPS: Cell<u64> = const { Cell::new(0) };
}

/// How many steps this thread has done, such as to compare a point with an edge, or an edge with
/// another. Only builds with debug assertions count them, for tests of how the work grows.
pub fn steps_done() -> u64 {
    #[cfg(debug_assertions)]
    return STEPS.get();
    #[cfg(not(debug_assertions))]
    0
}

/// Counts for [`steps_done`].
#[inline]
fn count_step() {
    #[cfg(debug_assertions)]
    STEPS.set(STEPS.get() + 1);
}

/// A vector in space; as a position on the sphere it has unit length.
///
/// Vectors compare by their coordinates in order, as S2 compares them.
#[derive(Debug, Clone, Copy, PartialEq, PartialOrd, Default)]
pub struct Point(pub [f64; 3]);

/// The radius of the earth in meters, a sphere for BigQuery.
pub const EARTH_RADIUS: f64 = 6_371_010.0;

/// An edge: the shorter arc from one point to another, or a single point twice.
pub type Edge = [Point; 2];

impl Point {
    /// The position at a longitude and a latitude in degrees.
    pub fn from_degrees(longitude: f64, latitude: f64) -> Point {
        Point::from_radians(
            longitude * (std::f64::consts::PI / 180.0),
            latitude * (std::f64::consts::PI / 180.0),
        )
    }

    /// The position at a longitude and a latitude in radians.
    pub fn from_radians(longitude: f64, latitude: f64) -> Point {
        let (sin_latitude, cos_latitude) = latitude.sin_cos();
        let (sin_longitude, cos_longitude) = longitude.sin_cos();
        Point([
            cos_longitude * cos_latitude,
            sin_longitude * cos_latitude,
            sin_latitude,
        ])
    }

    /// The longitude in degrees, from -180 to 180.
    pub fn longitude(self) -> f64 {
        // Adding zero makes a negative zero positive, for which the angle would be 180 degrees.
        (self.0[1] + 0.0).atan2(self.0[0] + 0.0) * (180.0 / std::f64::consts::PI)
    }

    /// The latitude in degrees, from -90 to 90.
    pub fn latitude(self) -> f64 {
        let [x, y, z] = self.0;
        (z + 0.0).atan2((x * x + y * y).sqrt()) * (180.0 / std::f64::consts::PI)
    }

    /// The scalar product.
    #[inline]
    pub fn dot(self, other: Point) -> f64 {
        self.0[0] * other.0[0] + self.0[1] * other.0[1] + self.0[2] * other.0[2]
    }

    /// The vector product.
    #[inline]
    #[must_use]
    pub fn cross(self, other: Point) -> Point {
        let ([a, b, c], [x, y, z]) = (self.0, other.0);
        Point([b * z - c * y, c * x - a * z, a * y - b * x])
    }

    /// The square of the length.
    #[inline]
    pub fn norm2(self) -> f64 {
        self.dot(self)
    }

    /// The length.
    #[inline]
    pub fn norm(self) -> f64 {
        self.norm2().sqrt()
    }

    /// The vector of unit length with this direction; the zero vector stays.
    #[must_use]
    pub fn normalize(self) -> Point {
        let norm = self.norm();
        if norm == 0.0 {
            return self;
        }
        self * (1.0 / norm)
    }

    /// The angle to `other` in radians, between 0 and π.
    pub fn angle(self, other: Point) -> f64 {
        self.cross(other).norm().atan2(self.dot(other))
    }

    /// A vector of unit length at a right angle to this one, chosen so that it rarely lies in a
    /// plane with others.
    #[must_use]
    pub fn ortho(self) -> Point {
        let mut other = Point([0.012, 0.0053, 0.00457]);
        other.0[(self.largest_component() + 2) % 3] = 1.0;
        self.cross(other).normalize()
    }

    /// The index of the coordinate with the largest magnitude.
    pub fn largest_component(self) -> usize {
        let [x, y, z] = self.0.map(f64::abs);
        if x > y {
            if x > z { 0 } else { 2 }
        } else if y > z {
            1
        } else {
            2
        }
    }
}

impl Add for Point {
    type Output = Point;
    #[inline]
    fn add(self, other: Point) -> Point {
        let ([a, b, c], [x, y, z]) = (self.0, other.0);
        Point([a + x, b + y, c + z])
    }
}

impl Sub for Point {
    type Output = Point;
    #[inline]
    fn sub(self, other: Point) -> Point {
        let ([a, b, c], [x, y, z]) = (self.0, other.0);
        Point([a - x, b - y, c - z])
    }
}

impl Mul<f64> for Point {
    type Output = Point;
    #[inline]
    fn mul(self, factor: f64) -> Point {
        Point(self.0.map(|coordinate| coordinate * factor))
    }
}

impl Neg for Point {
    type Output = Point;
    #[inline]
    fn neg(self) -> Point {
        Point(self.0.map(|coordinate| -coordinate))
    }
}

/// The hash of points without NaN, whose equality is reflexive.
impl Eq for Point {}

impl Hash for Point {
    fn hash<H: Hasher>(&self, state: &mut H) {
        for coordinate in self.0 {
            // -0 and 0 are equal and need the same hash.
            state.write_u64((coordinate + 0.0).to_bits());
        }
    }
}

/// Orders points by their coordinates.
pub fn compare(a: &Point, b: &Point) -> std::cmp::Ordering {
    a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal)
}

#[cfg(test)]
mod tests;
