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
//! Loops, and polygons made of nested loops.

use std::cell::OnceCell;
use std::cmp::Ordering;
use std::f64::consts::PI;

use super::crossing::{Crosser, angle_contains_vertex, robust_cross};
use super::predicates::{ordered_ccw, sign};
use super::tree::{Bounds, Crossings, Tree};
use super::{Edge, Point, compare, count_step};
use crate::hash::HashSet;

/// The point from which loops are known to have it inside or not. It is in the Arctic Ocean and
/// on no edge that a person would draw.
pub const ORIGIN: Point = Point([
    -0.009_999_466_435_025_02,
    0.002_592_454_260_932_412,
    0.999_946_643_502_502,
]);

/// A closed line without crossings, with the area to its left inside. A loop without vertices is
/// the whole sphere.
#[derive(Debug, Clone, PartialEq)]
pub struct Loop {
    vertices: Vec<Point>,
    /// In how many other loops of its polygon the loop lies.
    depth: u32,
    contains_origin: bool,
}

impl Loop {
    /// The loop through three or more different vertices.
    pub fn new(vertices: Vec<Point>) -> Loop {
        debug_assert!(vertices.len() >= 3);
        let mut result = Loop {
            vertices,
            depth: 0,
            contains_origin: false,
        };
        let [a, b, c] = [0, 1, 2].map(|at| result.vertices[at]);
        let b_inside = a != b && c != b && angle_contains_vertex(a, b, c);
        result.contains_origin = b_inside != result.contains(b);
        result
    }

    /// The loop with these vertices for which [`Loop::contains_origin`] and [`Loop::depth`] are
    /// already known.
    pub fn from_parts(vertices: Vec<Point>, depth: u32, contains_origin: bool) -> Loop {
        Loop {
            vertices,
            depth,
            contains_origin,
        }
    }

    /// The loop that has the whole sphere inside.
    pub fn full() -> Loop {
        Loop::from_parts(Vec::new(), 0, true)
    }

    /// The vertices, with the inside of the loop to the left.
    pub fn vertices(&self) -> &[Point] {
        &self.vertices
    }

    /// In how many other loops of its polygon the loop lies.
    pub fn depth(&self) -> u32 {
        self.depth
    }

    /// Whether the loop is the edge of a hole of its polygon, so that its inside is outside of
    /// the polygon.
    pub fn is_hole(&self) -> bool {
        self.depth % 2 == 1
    }

    /// Whether a fixed point near the North Pole is inside.
    pub fn contains_origin(&self) -> bool {
        self.contains_origin
    }

    /// The vertices with the inside of the polygon to the left.
    pub fn oriented_vertices(&self) -> impl DoubleEndedIterator<Item = Point> + '_ {
        let count = self.vertices.len();
        (0..count).map(move |at| self.vertices[if self.is_hole() { count - 1 - at } else { at }])
    }

    /// The vertices as [`Self::oriented_vertices`] has them, and the first of them again at the
    /// end.
    pub fn closed_vertices(&self) -> impl Iterator<Item = Point> + '_ {
        let first = self.oriented_vertices().next();
        self.oriented_vertices().chain(first)
    }

    /// The edges with the inside of the polygon to the left.
    pub fn oriented_edges(&self) -> impl Iterator<Item = Edge> + '_ {
        let count = self.vertices.len();
        (0..count).map(move |at| {
            if self.is_hole() {
                let from = count - 1 - at;
                [
                    self.vertices[from],
                    self.vertices[(from + count - 1) % count],
                ]
            } else {
                [self.vertices[at], self.vertices[(at + 1) % count]]
            }
        })
    }

    /// Whether a point is inside. Of loops that share a vertex without overlapping, at most one
    /// contains it.
    pub fn contains(&self, point: Point) -> bool {
        let Some((&last, _)) = self.vertices.split_last() else {
            return self.contains_origin;
        };
        let mut crosser = Crosser::new([ORIGIN, point], last);
        self.vertices
            .iter()
            .fold(self.contains_origin, |inside, &vertex| {
                inside != crosser.edge_or_vertex_crossing(vertex)
            })
    }

    /// Whether this loop contains another one, neither of which crosses the other. A loop
    /// contains itself.
    pub fn contains_nested(&self, other: &Loop) -> bool {
        if self.vertices.is_empty() || other.vertices.is_empty() {
            return self.vertices.is_empty();
        }
        let vertex = other.vertices[1];
        // From the second vertex on, and the first one last.
        let mut at = (1..self.vertices.len()).chain([0]);
        match at.find(|&at| self.vertices[at] == vertex) {
            Some(at) => self.contains_corner(at, other),
            None => self.contains(vertex),
        }
    }

    /// [`Self::contains_nested`] for many others, if `edges` has the edges of this loop.
    fn contains_nested_by(&self, edges: &Tree, other: &Loop) -> bool {
        let vertex = other.vertices[1];
        let mut shared = None;
        edges.visit(&Bounds::of_edge([vertex; 2]), &mut |at| {
            if self.vertices[at] == vertex {
                shared = Some(at);
            }
        });
        match shared {
            Some(at) => self.contains_corner(at, other),
            None => {
                let edge_at = |at| Some([self.vertices[at], self.vertex_after(at)]);
                self.contains_origin != edges.is_crossed_oddly([ORIGIN, vertex], edge_at)
            }
        }
    }

    /// [`Self::contains_nested`] for a loop whose second vertex is the one at `at` here.
    fn contains_corner(&self, at: usize, other: &Loop) -> bool {
        let count = self.vertices.len();
        let (a0, a2) = (
            self.vertices[(at + count - 1) % count],
            self.vertex_after(at),
        );
        let [b0, vertex, b2] = [0, 1, 2].map(|at| other.vertices[at]);
        ordered_ccw(a2, b2, b0, vertex) && ordered_ccw(b0, a0, a2, vertex)
    }

    fn vertex_after(&self, at: usize) -> Point {
        self.vertices[(at + 1) % self.vertices.len()]
    }

    /// A box around all of the loop, with its inside.
    fn bounds(&self) -> Bounds {
        if self.vertices.is_empty() {
            return Bounds::SPHERE;
        }
        let mut edges = Bounds::EMPTY;
        for edge in self.oriented_edges() {
            edges.add(&Bounds::of_edge(edge));
        }
        let vertices = self.vertices.iter().copied();
        Bounds::of_inside(edges, vertices, |point| self.contains(point))
    }

    fn invert(&mut self) {
        self.vertices.reverse();
        self.contains_origin = !self.contains_origin;
    }

    /// The loop with its inside and its outside swapped.
    #[must_use]
    pub fn inverted(mut self) -> Loop {
        self.invert();
        self
    }

    /// The loop with the smaller of its two sides inside.
    #[must_use]
    pub fn normalized(self) -> Loop {
        if curvature(&self.vertices) < -curvature_error(&self.vertices) {
            self.inverted()
        } else {
            self
        }
    }

    /// The area inside, on a sphere with the radius 1.
    pub fn area(&self) -> f64 {
        if self.vertices.is_empty() {
            return 4.0 * PI;
        }
        let mut sum = 0.0;
        let mut error = 0.0;
        surface_integral(&self.vertices, &mut |a, b, c| {
            let value = signed_area(a, b, c) - error;
            let total = sum + value;
            error = (total - sum) - value;
            sum = total;
        });
        let mut area = remainder_of_sphere(sum);
        if area == -2.0 * PI {
            area = 2.0 * PI;
        }
        if area.abs() <= curvature_error(&self.vertices) {
            // The sign of a tiny area is uncertain, that of the curvature is not.
            let curvature = curvature(&self.vertices);
            if curvature == 2.0 * PI {
                return 0.0;
            }
            if area <= 0.0 && curvature > 0.0 {
                return f64::MIN_POSITIVE;
            }
            if area >= 0.0 && curvature < 0.0 {
                area = -f64::MIN_POSITIVE;
            }
        }
        if area < 0.0 { area + 4.0 * PI } else { area }
    }

    /// The center of mass of the inside times its area, as a vector from the center of the
    /// sphere.
    pub fn centroid(&self) -> Point {
        let mut sum = Point::default();
        surface_integral(&self.vertices, &mut |a, b, c| {
            sum = sum + triangle_centroid(a, b, c);
        });
        sum
    }

    /// Why vertices, each with an edge to the next, do not make a loop, in the words of S2.
    pub fn error(vertices: &[Point]) -> Option<String> {
        let count = vertices.len();
        let edge = |at: usize| [vertices[at], vertices[(at + 1) % count]];
        let crossings = Crossings::new(count, &edge);
        let found = (0..count).find_map(|a| {
            let mut found: Option<(usize, bool)> = None;
            crossings.after(a, &mut |b, is_crossing| {
                if found.is_none_or(|(least, _)| b < least)
                    && (is_crossing || edge(a)[1] == edge(b)[1])
                {
                    found = Some((b, is_crossing));
                }
            });
            found.map(|(b, is_crossing)| ((a, b), is_crossing))
        });
        found.map(|((a, b), is_crossing)| {
            if is_crossing {
                format!("Edge {a} crosses edge {b}")
            } else {
                format!("Edge {a} has duplicate vertex with edge {b}")
            }
        })
    }
}

/// The remainder of the division by the area of the sphere that is nearest to 0.
fn remainder_of_sphere(area: f64) -> f64 {
    const SPHERE: f64 = 4.0 * PI;
    let mut remainder = area % SPHERE;
    if remainder.abs() > SPHERE / 2.0 {
        remainder -= SPHERE.copysign(remainder);
    }
    remainder
}

/// Splits what is to the left of a loop into triangles, negative ones among them, and calls
/// `visit` with each.
fn surface_integral(vertices: &[Point], visit: &mut dyn FnMut(Point, Point, Point)) {
    // Edges of the triangles that are nearly this long are too uncertain.
    const MAX_LENGTH: f64 = PI - 1e-5;
    let (Some(&first), Some(&last)) = (vertices.first(), vertices.last()) else {
        return;
    };
    let mut origin = first;
    for pair in vertices[1..].windows(2) {
        let [vertex, next] = [pair[0], pair[1]];
        if next.angle(origin) > MAX_LENGTH {
            let old_origin = origin;
            if origin == first {
                origin = robust_cross(first, vertex).normalize();
            } else if vertex.angle(first) < MAX_LENGTH {
                origin = first;
            } else {
                origin = first.cross(old_origin);
                visit(first, old_origin, origin);
            }
            visit(old_origin, vertex, origin);
        }
        visit(origin, vertex, next);
    }
    if origin != first {
        visit(origin, last, first);
    }
}

/// The area of a triangle, negative if it is clockwise.
fn signed_area(a: Point, b: Point, c: Point) -> f64 {
    count_step();
    f64::from(sign(a, b, c)) * triangle_area(a, b, c)
}

fn triangle_area(a: Point, b: Point, c: Point) -> f64 {
    let angle = |a: Point, b: Point| 2.0 * (a - b).norm().atan2((a + b).norm());
    let (sa, sb, sc) = (angle(b, c), angle(c, a), angle(a, b));
    let s = 0.5 * (sa + sb + sc);
    if s >= 3e-4 {
        let s2 = s * s;
        let least = s - sa.max(sb.max(sc));
        if least < 1e-2 * s * s2 * s2 {
            let (ab, bc, ac) = (robust_cross(a, b), robust_cross(b, c), robust_cross(a, c));
            let area = (ab.angle(ac) - ab.angle(bc) + bc.angle(ac)).max(0.0);
            if least < s * (0.1 * (area + 5e-15)) {
                return area;
            }
        }
    }
    let product =
        (0.5 * s).tan() * (0.5 * (s - sa)).tan() * (0.5 * (s - sb)).tan() * (0.5 * (s - sc)).tan();
    4.0 * product.max(0.0).sqrt().atan()
}

/// The center of mass of a triangle times its area, negated if it is clockwise.
fn triangle_centroid(a: Point, b: Point, c: Point) -> Point {
    let ratio = |a: Point, b: Point| {
        let angle = a.angle(b);
        if angle == 0.0 {
            1.0
        } else {
            angle / angle.sin()
        }
    };
    let (ra, rb, rc) = (ratio(b, c), ratio(c, a), ratio(a, b));
    // Cramer's rule for the point whose product with each vertex is half of the angle at the
    // opposite edge.
    let x = Point([a.0[0], b.0[0] - a.0[0], c.0[0] - a.0[0]]);
    let y = Point([a.0[1], b.0[1] - a.0[1], c.0[1] - a.0[1]]);
    let z = Point([a.0[2], b.0[2] - a.0[2], c.0[2] - a.0[2]]);
    let r = Point([ra, rb - ra, rc - ra]);
    Point([y.cross(z).dot(r), z.cross(x).dot(r), x.cross(y).dot(r)]) * 0.5
}

/// The angle by which a line turns to the left at `b` on its way from `a` to `c`.
pub(super) fn turn_angle(a: Point, b: Point, c: Point) -> f64 {
    count_step();
    let angle = robust_cross(a, b).angle(robust_cross(b, c));
    if sign(a, b, c) > 0 { angle } else { -angle }
}

/// The vertices without the parts where the loop goes back on itself.
fn without_spikes(vertices: &[Point]) -> Vec<Point> {
    let mut kept: Vec<Point> = Vec::with_capacity(vertices.len());
    for &vertex in vertices {
        if kept.last() == Some(&vertex) {
            continue;
        }
        if kept.len() >= 2 && kept[kept.len() - 2] == vertex {
            kept.pop();
            continue;
        }
        kept.push(vertex);
    }
    if kept.len() >= 2 && kept.first() == kept.last() {
        kept.pop();
    }
    if kept.len() < 3 {
        return Vec::new();
    }
    let count = kept.len();
    let mut spike = 0;
    while kept[spike + 1] == kept[count - spike - 1] || kept[spike] == kept[count - spike - 2] {
        spike += 1;
    }
    kept[spike..count - spike].to_vec()
}

/// Where to start in a loop and in which direction to go so that the result depends neither on
/// its first vertex nor on its direction: the index and whether to go backwards.
fn canonical_order(vertices: &[Point]) -> (usize, bool) {
    let count = vertices.len();
    let from = |(first, backwards): (usize, bool)| {
        (0..count).map(move |step| {
            let step = if backwards { count - step } else { step };
            vertices[(first + step) % count]
        })
    };
    let mut starts = vec![0];
    for at in 1..count {
        match compare(&vertices[at], &vertices[starts[0]]) {
            Ordering::Less => starts = vec![at],
            Ordering::Equal => starts.push(at),
            Ordering::Greater => {}
        }
    }
    let mut least = (starts[0], false);
    for start in starts {
        for order in [(start, false), (start, true)] {
            if order != least && from(order).partial_cmp(from(least)) == Some(Ordering::Less) {
                least = order;
            }
        }
    }
    least
}

/// By how much the angles that a loop turns by exceed those of a loop around half of the sphere:
/// 2π minus the area inside.
pub(super) fn curvature(vertices: &[Point]) -> f64 {
    if vertices.is_empty() {
        return -2.0 * PI;
    }
    let vertices = without_spikes(vertices);
    if vertices.is_empty() {
        return 2.0 * PI;
    }
    let (first, backwards) = canonical_order(&vertices);
    let count = vertices.len();
    let vertex = |step: usize| {
        let step = step % count;
        let step = if backwards { count - step } else { step };
        vertices[(first + step) % count]
    };
    let mut sum = turn_angle(vertex(count - 1), vertex(0), vertex(1));
    let mut compensation = 0.0;
    for step in 1..count {
        let mut angle = turn_angle(vertex(step - 1), vertex(step), vertex(step + 1));
        let old_sum = sum;
        angle += compensation;
        sum += angle;
        compensation = (old_sum - sum) + angle;
    }
    sum += compensation;
    let limit = 2.0 * PI - 4.0 * f64::EPSILON;
    let signed = if backwards { -sum } else { sum };
    signed.clamp(-limit, limit)
}

fn curvature_error(vertices: &[Point]) -> f64 {
    11.25 * f64::EPSILON * vertices.len() as f64
}

/// An area of the sphere bounded by loops that do not cross. The loops come in the order of a
/// walk that visits a loop before those inside it.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Polygon {
    loops: Vec<Loop>,
}

impl Polygon {
    /// The whole sphere.
    pub fn full() -> Polygon {
        Polygon {
            loops: vec![Loop::full()],
        }
    }

    /// The polygon of loops whose order and depths are already known.
    pub fn from_parts(loops: Vec<Loop>) -> Polygon {
        Polygon { loops }
    }

    /// The loops.
    pub fn loops(&self) -> &[Loop] {
        &self.loops
    }

    /// Whether the polygon has no area.
    pub fn is_empty(&self) -> bool {
        self.loops.is_empty()
    }

    /// Whether the polygon is the whole sphere.
    pub fn is_full(&self) -> bool {
        self.loops.len() == 1 && self.loops[0].vertices.is_empty()
    }

    /// The outer loops, each followed by the holes in it. A loop inside a hole is an outer one
    /// again.
    pub fn shells(&self) -> impl Iterator<Item = Vec<&Loop>> + '_ {
        let shells = self.loops.iter().enumerate();
        shells
            .filter(|(_, each)| !each.is_hole())
            .map(|(at, shell)| {
                let holes = self.loops[at + 1..]
                    .iter()
                    .take_while(|each| each.depth > shell.depth)
                    .filter(|each| each.depth == shell.depth + 1);
                std::iter::once(shell).chain(holes).collect()
            })
    }

    /// Builds a polygon out of loops that each have the smaller side inside, by which of them
    /// lie in others.
    pub fn from_nested(loops: Vec<Loop>) -> Polygon {
        let order = nesting(&loops);
        Polygon::in_order(loops, &order)
    }

    /// Takes the loops at the positions in `order`, with the depths there.
    fn in_order(loops: Vec<Loop>, order: &[(usize, u32)]) -> Polygon {
        let mut loops: Vec<Option<Loop>> = loops.into_iter().map(Some).collect();
        let take = |&(at, depth): &(usize, u32)| {
            let mut taken: Loop = loops[at].take()?;
            taken.depth = depth;
            Some(taken)
        };
        Polygon {
            loops: order.iter().filter_map(take).collect(),
        }
    }

    /// Builds a polygon out of loops that have its inside to their left.
    pub fn from_oriented(mut loops: Vec<Loop>) -> Polygon {
        let contained_origin: Vec<bool> = loops.iter().map(Loop::contains_origin).collect();
        for each in &mut loops {
            let curvature = curvature(&each.vertices);
            let is_larger = if curvature.abs() > curvature_error(&each.vertices) {
                curvature < 0.0
            } else {
                each.contains_origin
            };
            if is_larger {
                each.invert();
            }
        }
        let order = nesting(&loops);
        // The innermost loop with the origin inside, or any one, tells which side is inside.
        let innermost = order
            .iter()
            .rev()
            .find(|&&(at, _)| loops[at].contains_origin)
            .or_else(|| order.first())
            .map(|&(at, _)| contained_origin[at]);
        let mut polygon = Polygon::in_order(loops, &order);
        if innermost.is_some_and(|contained| contained != polygon.contains_origin()) {
            polygon.invert();
        }
        polygon
    }

    fn invert(&mut self) {
        let curvatures: Vec<f64> = self
            .loops
            .iter()
            .map(|each| curvature(&each.vertices))
            .collect();
        let mut best = 0;
        for at in 1..self.loops.len() {
            if self.loops[at].depth == 0
                && (curvatures[at] < curvatures[best]
                    || (curvatures[at] == curvatures[best]
                        && compare_loops(&self.loops[at], &self.loops[best]).is_lt()))
            {
                best = at;
            }
        }
        self.loops[best].invert();
        let mut inside = self.loops.split_off(best);
        let end = inside[1..]
            .iter()
            .position(|each| each.depth == 0)
            .map_or(inside.len(), |at| at + 1);
        let after = inside.split_off(end);
        let mut inside = inside.into_iter();
        let mut loops: Vec<Loop> = inside.next().into_iter().collect();
        for mut each in std::mem::take(&mut self.loops).into_iter().chain(after) {
            each.depth += 1;
            loops.push(each);
        }
        for mut each in inside {
            each.depth -= 1;
            loops.push(each);
        }
        self.loops = loops;
    }

    /// Whether a fixed point near the North Pole is inside.
    pub fn contains_origin(&self) -> bool {
        self.loops
            .iter()
            .fold(false, |inside, each| inside != each.contains_origin)
    }

    /// Whether a point is inside. Of polygons that share a vertex without overlapping, at most
    /// one contains it.
    pub fn contains(&self, point: Point) -> bool {
        self.loops
            .iter()
            .fold(false, |inside, each| inside != each.contains(point))
    }

    /// The area, on a sphere with the radius 1.
    pub fn area(&self) -> f64 {
        self.loops.iter().fold(0.0, |area, each| {
            area + if each.is_hole() {
                -each.area()
            } else {
                each.area()
            }
        })
    }

    /// The center of mass times the area, as a vector from the center of the sphere.
    pub fn centroid(&self) -> Point {
        self.loops.iter().fold(Point::default(), |sum, each| {
            let centroid = each.centroid();
            sum + if each.is_hole() { -centroid } else { centroid }
        })
    }
}

/// The order of loops in a polygon, with the depth of each.
fn nesting(loops: &[Loop]) -> Vec<(usize, u32)> {
    if loops.len() == 1 {
        return vec![(0, 0)];
    }
    /// With fewer it takes longer to make trees of the edges.
    const LEAST_LOOPS: usize = 16;

    let mut trees: Vec<OnceCell<Tree>> = Vec::new();
    trees.resize_with(loops.len(), OnceCell::new);
    let contains = |outer: usize, inner: usize| {
        let [outer_loop, inner_loop] = [outer, inner].map(|at| &loops[at]);
        if loops.len() < LEAST_LOOPS
            || outer_loop.vertices.is_empty()
            || inner_loop.vertices.is_empty()
        {
            return outer_loop.contains_nested(inner_loop);
        }
        let count = outer_loop.vertices.len();
        let edges = (0..count).map(|at| [outer_loop.vertices[at], outer_loop.vertex_after(at)]);
        let edges = trees[outer].get_or_init(|| Tree::new(edges));
        outer_loop.contains_nested_by(edges, inner_loop)
    };
    let boxes: Vec<Bounds> = loops.iter().map(Loop::bounds).collect();
    let tree = Tree::of_boxes(boxes.iter().copied());
    let outermost = loops.len();
    // The smallest loop around each one, of those before `new`.
    let mut parents: Vec<usize> = Vec::with_capacity(loops.len());
    let mut near = Vec::new();
    for (new, bounds) in boxes.iter().enumerate() {
        near.clear();
        tree.visit(bounds, &mut |other| near.push(other));
        near.retain(|&other| other < new);
        near.sort_unstable();
        let mut parent = outermost;
        while let Some(&child) = near
            .iter()
            .find(|&&child| parents[child] == parent && contains(child, new))
        {
            parent = child;
        }
        for &sibling in &near {
            if parents[sibling] == parent && contains(new, sibling) {
                parents[sibling] = new;
            }
        }
        parents.push(parent);
    }
    // The loops in each loop, and at the end those in none.
    let mut children: Vec<Vec<usize>> = vec![Vec::new(); loops.len() + 1];
    for (child, &parent) in parents.iter().enumerate() {
        children[parent].push(child);
    }
    let mut order = Vec::with_capacity(loops.len());
    let mut pending: Vec<(usize, u32)> = Vec::new();
    let mut add_children = |of: usize, depth: u32, pending: &mut Vec<(usize, u32)>| {
        let children = std::mem::take(&mut children[of]);
        pending.extend(children.into_iter().rev().map(|child| (child, depth)));
    };
    add_children(outermost, 0, &mut pending);
    while let Some((at, depth)) = pending.pop() {
        order.push((at, depth));
        add_children(at, depth + 1, &mut pending);
    }
    order
}

fn compare_loops(a: &Loop, b: &Loop) -> Ordering {
    let count = a.vertices.len();
    let walk = |each: &Loop| {
        let (first, backwards) = canonical_order(&each.vertices);
        let vertices = (0..count).map(move |step| {
            each.vertices[(first + if backwards { count - step } else { step }) % count]
        });
        (backwards, vertices.collect::<Vec<Point>>())
    };
    count.cmp(&b.vertices.len()).then_with(|| {
        let ((a_backwards, a), (b_backwards, b)) = (walk(a), walk(b));
        b_backwards
            .cmp(&a_backwards)
            .then_with(|| a.partial_cmp(&b).unwrap_or(Ordering::Equal))
    })
}

/// The edges of rings, each with the number of the ring and its place in it.
fn ring_edges(rings: &[Vec<Point>]) -> Vec<(usize, usize, Edge)> {
    let edges = rings.iter().enumerate().flat_map(|(chain, ring)| {
        let count = ring.len();
        (0..count).map(move |at| (chain, at, [ring[at], ring[(at + 1) % count]]))
    });
    edges.collect()
}

/// Why rings that are to have the inside of a polygon to their left do not bound one, in the
/// words of S2: they share edges or cross.
pub fn crossing_error(rings: &[Vec<Point>]) -> Option<String> {
    let edges = ring_edges(rings);
    let mut seen = HashSet::default();
    for &(_, _, [a, b]) in &edges {
        if seen.contains(&[b, a]) || !seen.insert([a, b]) {
            return Some("One or more duplicate polygon edges detected".to_owned());
        }
    }
    let edge = |at: usize| edges[at].2;
    let crossings = Crossings::new(edges.len(), &edge);
    let (a, b) = (0..edges.len()).find_map(|a| {
        let mut crossed: Option<usize> = None;
        crossings.after(a, &mut |b, is_crossing| {
            if is_crossing && crossed.is_none_or(|least| b < least) {
                crossed = Some(b);
            }
        });
        crossed.map(|b| (a, b))
    })?;
    if has_inside_on_the_right(rings) {
        return Some(INSIDE_ON_THE_RIGHT.to_owned());
    }
    let ((a_chain, a_edge, _), (b_chain, b_edge, _)) = (edges[a], edges[b]);
    Some(format!(
        "Chain {a_chain} edge {a_edge} crosses chain {b_chain} edge {b_edge}"
    ))
}

/// Why rings without [`crossing_error`] do not have the inside of a polygon to their left, in the
/// words of S2.
pub fn orientation_error(rings: &[Vec<Point>]) -> Option<String> {
    if has_inside_on_the_right(rings) {
        Some(INSIDE_ON_THE_RIGHT.to_owned())
    } else if chains_cross_at_vertex(rings) {
        Some("Shape 0 has one or more chains that cross at a vertex".to_owned())
    } else {
        None
    }
}

/// What S2 says of rings of which one goes the wrong way round.
pub const INSIDE_ON_THE_RIGHT: &str = "Shape 0 has one or more edges with interior on the right.";

fn has_inside_on_the_right(rings: &[Vec<Point>]) -> bool {
    let edges = ring_edges(rings);
    let mut origin = None;
    rings.iter().any(|ring| {
        // The first vertex that has the inside on one side only.
        let found = ring.iter().find_map(|&vertex| {
            // By how much the winding number of the vertex exceeds that of the origin.
            let mut winding = 0;
            let mut around = VertexEdges::new(vertex);
            let mut crosser = Crosser::new([ORIGIN, vertex], vertex);
            for &(_, _, [from, to]) in &edges {
                crosser.move_to(from);
                winding += crosser.signed_edge_or_vertex_crossing(to);
                if from == vertex {
                    around.add(to, 1);
                } else if to == vertex {
                    around.add(from, -1);
                }
            }
            let sign = around.contains_sign();
            (sign != 0).then_some((winding, i32::from(sign > 0)))
        });
        // The first ring tells whether the origin is inside.
        found.is_some_and(|(winding, inside)| {
            let origin = *origin.get_or_insert_with(|| (inside - winding).rem_euclid(2));
            origin + winding != inside
        })
    })
}

/// Whether two rings that touch at a vertex change sides there.
fn chains_cross_at_vertex(rings: &[Vec<Point>]) -> bool {
    let mut vertices: Vec<(Point, usize, usize)> = rings
        .iter()
        .enumerate()
        .flat_map(|(chain, ring)| {
            ring.iter()
                .enumerate()
                .map(move |(at, &vertex)| (vertex, chain, at))
        })
        .collect();
    crate::stable_sort::sort_by(&mut vertices, |a, b| compare(&a.0, &b.0));
    vertices
        .chunk_by(|a, b| a.0 == b.0)
        .filter(|shared| shared.len() > 1)
        .any(|shared| {
            let wedge = |&(_, chain, at): &(Point, usize, usize)| {
                let ring = &rings[chain];
                let count = ring.len();
                (ring[(at + count - 1) % count], ring[(at + 1) % count])
            };
            shared.iter().enumerate().any(|(index, first)| {
                let (vertex, chain, _) = *first;
                let (from, to) = wedge(first);
                shared[index + 1..].iter().any(|second| {
                    let (other_from, other_to) = wedge(second);
                    // Both ends of the other chain are on the same side of this one.
                    second.1 != chain
                        && ordered_ccw(to, other_from, from, vertex)
                            != ordered_ccw(to, other_to, from, vertex)
                })
            })
        })
}

/// Tells from the edges at a vertex whether a polygon contains it.
pub(super) struct VertexEdges {
    vertex: Point,
    /// The other ends, with the number of edges to each minus those from it.
    ends: Vec<(Point, i32)>,
}

impl VertexEdges {
    pub(super) fn new(vertex: Point) -> VertexEdges {
        VertexEdges {
            vertex,
            ends: Vec::new(),
        }
    }

    /// Adds an edge: `direction` is 1 for one that leaves the vertex and -1 for one that arrives.
    pub(super) fn add(&mut self, end: Point, direction: i32) {
        match self.ends.iter_mut().find(|(other, _)| *other == end) {
            Some((_, count)) => *count += direction,
            None => self.ends.push((end, direction)),
        }
    }

    /// 1 if the polygon contains the vertex, -1 if it does not, and 0 if every edge has one that
    /// goes the other way.
    pub(super) fn contains_sign(&self) -> i32 {
        let reference = self.vertex.ortho();
        let mut best = (reference, 0);
        for &(end, count) in &self.ends {
            if count != 0 && ordered_ccw(reference, best.0, end, self.vertex) {
                best = (end, count);
            }
        }
        best.1
    }
}
