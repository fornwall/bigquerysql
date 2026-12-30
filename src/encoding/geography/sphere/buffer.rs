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

//! What is within a distance of points, lines and polygons.

use std::f64::consts::{FRAC_PI_2, PI};

use super::builder::Snapping;
use super::crossing::{Crosser, angle_contains_vertex, robust_cross};
use super::distance::{ChordAngle, point_on_ray_by_chord};
use super::limits::{GoesOn, Unfinished};
use super::overlay::Region;
use super::polygon::{ORIGIN, Polygon};
use super::predicates::sign;
use super::winding::wound_around;
use super::{Point, ROUNDING};

/// The side of a line on which its buffer is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LineSide {
    /// To the left when going along the line.
    Left,
    /// To the right when going along the line.
    Right,
    /// On both.
    Both,
}

/// How a buffer looks.
#[derive(Debug, Clone, Copy)]
pub struct BufferShape {
    /// The distance in radians. A negative one takes that much away from polygons.
    pub radius: f64,
    /// How much nearer than the radius the edge of the buffer can come, as a fraction of it.
    pub error: f64,
    /// Whether the buffer of a line ends where the line does.
    pub is_flat: bool,
    /// Where the buffer of a line is.
    pub side: LineSide,
}

impl BufferShape {
    /// The least [`BufferShape::error`]; a smaller one counts as this.
    pub const LEAST_ERROR: f64 = 1e-6;
    /// The most edges that [`BufferShape::error_with_edges`] has for a circle.
    pub const MOST_EDGES: f64 = 1_570.796_850_397_957_3;

    /// The error of a circle that is made of a number of edges, at least 2.
    pub fn error_with_edges(edges: f64) -> f64 {
        1.0 - (PI / edges.clamp(2.0, Self::MOST_EDGES)).cos() + 1e-15
    }
}

/// The points at most as far from a region as `shape` says. They are a polygon.
///
/// # Errors
///
/// [`Unfinished`] if the edges at that distance cross too often or `goes_on` says no.
pub fn buffer(
    region: &Region,
    shape: BufferShape,
    snapping: Snapping,
    goes_on: GoesOn<'_>,
) -> Result<Polygon, Unfinished> {
    let error = shape.error.clamp(BufferShape::LEAST_ERROR, 1.0);
    let radius = shape.radius.abs();
    let error = (2.0 * ROUNDING).max(error * radius);
    // What the position of a point at a distance from another one can be off by.
    let most_error = ((4.0 + 2.0 / 3f64.sqrt()) + 6.0 + 3.0) * ROUNDING + error;
    if radius <= most_error {
        return Ok(region.polygon().clone());
    }
    // Any other point can be the reference if a path comes too near to the first one.
    let others = (1..).map(|at| Point::from_degrees(f64::from(at) * 17.0, 3.0));
    let polygon = std::iter::once(ORIGIN).chain(others).find_map(|reference| {
        let is_inside = region.contains(reference);
        let mut outline = Outline::new(shape, radius, error, most_error, reference);
        outline.winding = i32::from(is_inside);
        outline.add(region);
        let around = (reference, outline.winding);
        wound_around(&outline.paths, around, snapping, goes_on).transpose()
    });
    polygon.unwrap_or_else(|| Ok(Polygon::default()))
}

/// The largest angle between two points on a circle for which the edge between them is not nearer
/// than `error` to it.
fn longest_edge(radius: f64, error: f64) -> f64 {
    let step = 2.0 * PI / 3.0 + 1e-15;
    let least = radius - error;
    if radius < FRAC_PI_2 {
        step.min(2.0 * (least.tan() / radius.tan()).acos())
    } else if least > FRAC_PI_2 {
        step.min(2.0 * (radius.tan() / least.tan()).acos())
    } else {
        step
    }
}

/// Paths around buffers, with how often they go around a reference point. A path can go around a
/// point more than once, and clockwise around one that is outside.
struct Outline {
    /// 1 if the buffer is added, and -1 if it is taken away.
    sign: f64,
    radius: ChordAngle,
    is_flat: bool,
    side: LineSide,
    /// The angles between vertices around the vertex of a line or a polygon, around a point, and
    /// along an edge. An edge needs no vertices on it if its offset is a point.
    vertex_step: ChordAngle,
    point_step: ChordAngle,
    edge_step: Option<ChordAngle>,
    reference: Point,
    winding: i32,
    paths: Vec<Vec<Point>>,
    path: Vec<Point>,
    /// The first vertex and the last one, of the input and of the path. What is between the two
    /// last ones sweeps over the buffer.
    input: Option<[Point; 2]>,
    offset: Option<[Point; 2]>,
}

impl Outline {
    fn new(
        shape: BufferShape,
        radius: f64,
        error: f64,
        most_error: f64,
        reference: Point,
    ) -> Outline {
        let is_everything = radius + most_error >= PI;
        let vertex_step = longest_edge(radius, error);
        let edge_radius = FRAC_PI_2 - radius;
        Outline {
            sign: shape.radius.signum(),
            radius: if is_everything {
                ChordAngle::STRAIGHT
            } else {
                ChordAngle::from_radians(radius)
            },
            is_flat: shape.is_flat,
            side: shape.side,
            vertex_step: ChordAngle::from_radians(vertex_step),
            point_step: ChordAngle::from_radians(
                2.0 * PI / (2.0 * PI / vertex_step).ceil() + 1e-15,
            ),
            edge_step: (edge_radius > most_error)
                .then(|| ChordAngle::from_radians(longest_edge(edge_radius, error))),
            reference,
            winding: 0,
            paths: Vec::new(),
            path: Vec::new(),
            input: None,
            offset: None,
        }
    }

    fn is_everything(&self) -> bool {
        self.radius >= ChordAngle::STRAIGHT
    }

    fn is_added(&self) -> bool {
        self.sign > 0.0
    }

    fn add(&mut self, region: &Region) {
        for (dimension, vertices) in region.chains() {
            match dimension {
                0 | 1 if !self.is_added() => {}
                _ if self.is_everything() => self.winding += i32::from(self.is_added()),
                0 => self.add_point(vertices[0]),
                1 => self.add_line(vertices),
                _ => self.add_loop(&vertices),
            }
        }
    }

    /// Goes on to a vertex of the input.
    fn pass(&mut self, vertex: Point) {
        match (&mut self.input, self.offset) {
            (Some([_, last]), Some([_, offset])) => {
                let swept = [*last, offset, vertex];
                *last = vertex;
                self.sweep(swept);
            }
            (input, _) => *input = Some([vertex, vertex]),
        }
    }

    /// Adds a vertex to the path.
    fn put(&mut self, vertex: Point) {
        self.path.push(vertex);
        match (&mut self.offset, self.input) {
            (Some([_, last]), Some([_, input])) => {
                let swept = [input, *last, vertex];
                *last = vertex;
                self.sweep(swept);
            }
            (offset, _) => *offset = Some([vertex, vertex]),
        }
    }

    /// Adds the vertex at the radius from `from` in a direction.
    fn put_offset(&mut self, from: Point, direction: Point) {
        self.put(point_on_ray_by_chord(from, direction, self.radius));
    }

    /// Counts the reference point if it is in a triangle.
    fn sweep(&mut self, [a, b, c]: [Point; 3]) {
        let sign = sign(a, b, c);
        if sign == 0 {
            return;
        }
        let mut is_inside = angle_contains_vertex(a, b, c) == (sign > 0);
        let mut crosser = Crosser::new([b, self.reference], a);
        for vertex in [b, c, a] {
            is_inside ^= crosser.edge_or_vertex_crossing(vertex);
        }
        if is_inside {
            self.winding += sign;
        }
    }

    /// Sweeps back to where the path started.
    fn close(&mut self) {
        if let (Some([input, last_input]), Some([offset, last_offset])) = (self.input, self.offset)
        {
            self.sweep([last_input, last_offset, input]);
            self.sweep([input, last_offset, offset]);
        }
    }

    fn finish_path(&mut self) {
        self.paths.push(std::mem::take(&mut self.path));
        self.input = None;
        self.offset = None;
    }

    fn add_point(&mut self, point: Point) {
        self.pass(point);
        let mut start = point.ortho();
        let mut angle = ChordAngle::ZERO;
        for _ in 0..4 {
            let across = point.cross(start).normalize();
            while angle < ChordAngle::RIGHT {
                self.put_offset(point, point_on_ray_by_chord(start, across, angle));
                angle = angle.plus(self.point_step);
            }
            angle = angle.minus(ChordAngle::RIGHT);
            start = across;
        }
        self.close();
        self.finish_path();
    }

    /// The direction from an edge to its offset.
    fn axis(&self, a: Point, b: Point) -> Point {
        robust_cross(b, a).normalize() * self.sign
    }

    /// Goes around a vertex from the direction `start` to `end`, without the last vertex there.
    fn turn(&mut self, vertex: Point, start: Point, end: Point) {
        let across = vertex.cross(start).normalize() * self.sign;
        let span = ChordAngle::between(start, end);
        let mut angle = ChordAngle::ZERO;
        loop {
            self.put_offset(vertex, point_on_ray_by_chord(start, across, angle));
            angle = angle.plus(self.vertex_step);
            if angle >= span {
                break;
            }
        }
    }

    /// Goes along an edge, without the last vertex there.
    fn follow(&mut self, a: Point, b: Point) {
        let axis = self.axis(a, b);
        if let Some(step) = self.edge_step {
            let along = a.cross(axis).normalize() * self.sign;
            let span = ChordAngle::between(a, b);
            let mut angle = ChordAngle::ZERO;
            loop {
                self.put_offset(point_on_ray_by_chord(a, along, angle), axis);
                angle = angle.plus(step);
                if angle >= span {
                    break;
                }
            }
        } else {
            self.put(axis);
        }
        self.pass(b);
    }

    /// Adds the vertex that [`Self::follow`] has left out.
    fn end_edge(&mut self, a: Point, b: Point) {
        if self.edge_step.is_some() {
            self.put_offset(b, self.axis(a, b));
        }
    }

    /// Goes along an edge and around its end.
    fn follow_and_turn(&mut self, a: Point, b: Point, c: Point) {
        self.follow(a, b);
        if self.sign * f64::from(sign(a, b, c)) >= 0.0 {
            let end = self.axis(b, c);
            self.turn(b, self.axis(a, b), end);
            if self.edge_step.is_none() {
                self.put_offset(b, end);
            }
        } else {
            // On the inner side of a turn, the offsets of the two edges can cross in a way that
            // counts wrong. They do not if the path goes through the vertex.
            self.end_edge(a, b);
            self.put(b);
        }
    }

    fn start_line(&mut self, a: Point, b: Point) {
        let axis = self.axis(a, b);
        match (self.is_flat, self.side) {
            (true, LineSide::Both) => self.put_offset(a, -axis),
            (true, LineSide::Left | LineSide::Right) => {}
            (false, LineSide::Both) => self.turn(a, -axis, axis),
            (false, LineSide::Left | LineSide::Right) => {
                self.turn(a, axis.cross(a).normalize(), axis);
            }
        }
    }

    fn end_line(&mut self, a: Point, b: Point) {
        let axis = self.axis(a, b);
        match (self.is_flat, self.side) {
            (true, _) => self.end_edge(a, b),
            (false, LineSide::Both) => self.turn(b, axis, -axis),
            (false, LineSide::Left | LineSide::Right) => {
                let end = b.cross(axis).normalize();
                self.turn(b, axis, end);
                self.put_offset(b, end);
            }
        }
    }

    fn add_line(&mut self, mut line: Vec<Point>) {
        // The left side of a line is the right one of the line that goes the other way.
        if self.side == LineSide::Left {
            line.reverse();
        }
        let ([first, second, ..], [.., before_last, last]) = (&line[..], &line[..]) else {
            return;
        };
        self.pass(*first);
        self.start_line(*first, *second);
        for vertices in line.windows(3) {
            self.follow_and_turn(vertices[0], vertices[1], vertices[2]);
        }
        self.follow(*before_last, *last);
        self.end_line(*before_last, *last);
        if self.side == LineSide::Both {
            for vertices in line.windows(3).rev() {
                self.follow_and_turn(vertices[2], vertices[1], vertices[0]);
            }
            self.follow(*second, *first);
            self.close();
        } else {
            self.path.extend(line.iter().rev());
        }
        self.finish_path();
    }

    fn add_loop(&mut self, vertices: &[Point]) {
        let count = vertices.len();
        self.pass(vertices[0]);
        for at in 0..count {
            let [a, b, c] = [at, at + 1, at + 2].map(|at| vertices[at % count]);
            self.follow_and_turn(a, b, c);
        }
        self.close();
        self.finish_path();
    }
}
