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
//! The cells of S2: each of the six faces of a cube around the sphere, divided into quarters up
//! to thirty times, numbered along a Hilbert curve.

use super::Point;

/// The level of the smallest cells.
pub const MAX_LEVEL: u32 = 30;
/// How many of the smallest cells there are along one side of a face.
const MAX_SIZE: i32 = 1 << MAX_LEVEL;

const SWAP: usize = 1;
/// The quarters `2 * i + j` of a cell in the order of the curve, by the orientation of the curve
/// in the cell.
const POSITION_TO_IJ: [[u32; 4]; 4] = [[0, 1, 3, 2], [0, 2, 3, 1], [3, 2, 0, 1], [3, 1, 0, 2]];
/// How the orientation changes from a cell to its quarters.
const POSITION_TO_ORIENTATION: [usize; 4] = [1, 0, 0, 3];

/// The number of a cell: three bits for the face, two for each quarter, and a one bit.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct CellId(pub u64);

impl CellId {
    /// The smallest cell that holds a point.
    pub fn of_point(point: Point) -> CellId {
        let (face, u, v) = face_uv(point);
        let ij = |uv: f64| {
            let position = (f64::from(MAX_SIZE) * uv_to_st(uv) - 0.5).round_ties_even();
            (position as i32).clamp(0, MAX_SIZE - 1)
        };
        CellId::from_face_ij(face, ij(u), ij(v))
    }

    /// The smallest cell at the position `i`, `j` of a face.
    pub fn from_face_ij(face: usize, i: i32, j: i32) -> CellId {
        let mut orientation = face & SWAP;
        let mut id = face as u64;
        for level in (0..MAX_LEVEL).rev() {
            let ij = (((i >> level) & 1) * 2 + ((j >> level) & 1)) as u32;
            let position = POSITION_TO_IJ[orientation]
                .iter()
                .position(|&quarter| quarter == ij)
                .unwrap_or_default();
            id = (id << 2) | position as u64;
            orientation ^= POSITION_TO_ORIENTATION[position];
        }
        CellId((id << 1) | 1)
    }

    /// The cell that is a whole face.
    pub fn of_face(face: usize) -> CellId {
        CellId(((face as u64) << 61) | (1 << 60))
    }

    /// The face the cell is on, from 0 to 5.
    pub fn face(self) -> usize {
        (self.0 >> 61) as usize
    }

    fn lowest_bit(self) -> u64 {
        self.0 & self.0.wrapping_neg()
    }

    /// How many times the face was divided to get to this cell.
    pub fn level(self) -> u32 {
        MAX_LEVEL - self.0.trailing_zeros() / 2
    }

    /// The cell of a lower level that holds this one.
    #[must_use]
    pub fn parent(self, level: u32) -> CellId {
        let lowest_bit = 1u64 << (2 * (MAX_LEVEL - level));
        CellId((self.0 & lowest_bit.wrapping_neg()) | lowest_bit)
    }

    /// The four quarters of the cell along the curve.
    pub fn children(self) -> [CellId; 4] {
        let lowest_bit = self.lowest_bit();
        let first = self.0 - lowest_bit + (lowest_bit >> 2);
        [0, 1, 2, 3].map(|position| CellId(first + position * (lowest_bit >> 1)))
    }

    /// Whether the cell holds the other one.
    pub fn contains(self, other: CellId) -> bool {
        (self.first_leaf()..=self.last_leaf()).contains(&other)
    }

    /// The first of the smallest cells in this one.
    #[must_use]
    pub fn first_leaf(self) -> CellId {
        CellId(self.0 - (self.lowest_bit() - 1))
    }

    /// The last of the smallest cells in this one.
    #[must_use]
    pub fn last_leaf(self) -> CellId {
        CellId(self.0 + (self.lowest_bit() - 1))
    }

    /// The position on the face of the corner of the cell with the lowest `i` and `j`, in units
    /// of the smallest cells.
    pub fn to_ij(self) -> (i32, i32) {
        let mut orientation = self.face() & SWAP;
        let (mut i, mut j) = (0, 0);
        for level in 1..=self.level() {
            let position = (self.0 >> (2 * (MAX_LEVEL - level) + 1)) as usize & 3;
            let ij = POSITION_TO_IJ[orientation][position] as i32;
            i |= (ij >> 1) << (MAX_LEVEL - level);
            j |= (ij & 1) << (MAX_LEVEL - level);
            orientation ^= POSITION_TO_ORIENTATION[position];
        }
        (i, j)
    }

    /// How many of the smallest cells there are along one side of the cell.
    pub fn size(self) -> i32 {
        1 << (MAX_LEVEL - self.level())
    }

    /// The bounds of the cell on its face: the lowest and highest `u`, and the same for `v`.
    pub fn bounds_uv(self) -> [[f64; 2]; 2] {
        let (i, j) = self.to_ij();
        [i, j].map(|low| [low, low + self.size()].map(ij_to_uv))
    }

    /// The corners of the cell, counterclockwise.
    pub fn vertices(self) -> [Point; 4] {
        let [[u0, u1], [v0, v1]] = self.bounds_uv();
        [(u0, v0), (u1, v0), (u1, v1), (u0, v1)]
            .map(|(u, v)| face_uv_to_point(self.face(), u, v).normalize())
    }
}

/// The coordinate on a face of the lower side of the smallest cells at a position.
pub fn ij_to_uv(position: i32) -> f64 {
    st_to_uv(1.0 / f64::from(MAX_SIZE) * f64::from(position))
}

/// From a coordinate in which the cells have equal sizes to one on the face of the cube.
pub fn st_to_uv(s: f64) -> f64 {
    if s >= 0.5 {
        1.0 / 3.0 * (4.0 * s * s - 1.0)
    } else {
        1.0 / 3.0 * (1.0 - 4.0 * (1.0 - s) * (1.0 - s))
    }
}

/// The inverse of [`st_to_uv`].
pub fn uv_to_st(u: f64) -> f64 {
    if u >= 0.0 {
        0.5 * (1.0 + 3.0 * u).sqrt()
    } else {
        1.0 - 0.5 * (1.0 - 3.0 * u).sqrt()
    }
}

/// The face of the cube that a point is projected to, and the coordinates there.
pub fn face_uv(point: Point) -> (usize, f64, f64) {
    let axis = point.largest_component();
    let [x, y, z] = point.0;
    match (axis, point.0[axis] < 0.0) {
        (0, false) => (0, y / x, z / x),
        (1, false) => (1, -x / y, z / y),
        (_, false) => (2, -x / z, -y / z),
        (0, true) => (3, z / x, y / x),
        (1, true) => (4, z / y, -x / y),
        (_, true) => (5, -y / z, -x / z),
    }
}

/// The point of the cube at a position on one of its faces; it does not have unit length.
pub fn face_uv_to_point(face: usize, u: f64, v: f64) -> Point {
    Point(match face {
        0 => [1.0, u, v],
        1 => [-u, 1.0, v],
        2 => [-u, -v, 1.0],
        3 => [-1.0, -v, -u],
        4 => [v, -1.0, -u],
        _ => [v, u, -1.0],
    })
}
