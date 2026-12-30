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
//! Combines two regions: what is in one of them, in both, or in one but not in the other.

use std::sync::OnceLock;

pub use super::builder::Snapping;
use super::builder::snap;
use super::crossing::{crossing_sign, intersection, vertex_crossing};
use super::graph::{
    BEFORE_REDUCTION, Graph, InputSet, InputSets, Link, UNDIRECTED_POLYGON_EDGES, reduce,
};
use super::limits::{GoesOn, MOST_CROSSINGS, Unfinished, count};
use super::polygon::{ORIGIN, Polygon, turn_angle};
use super::predicates::{ordered_ccw, sign};
use super::simplify::simplify;
use super::tree::{Bounds, Tree};
use super::{Edge, Point, compare};
use crate::stable_sort::sort_by_key;

/// Points, lines and a polygon, ready to be combined with others.
#[derive(Debug, Clone, Default)]
pub struct Region {
    edges: Vec<Edge>,
    chains: Vec<Chain>,
    polygon: Polygon,
    /// The number of the first edge of the polygon, after which only others of it come.
    first_side: usize,
    contains_origin: bool,
    tree: Tree,
    // What takes a look at every edge is computed once, when it is needed.
    area: OnceLock<f64>,
    bounds: OnceLock<Bounds>,
    line_ends: OnceLock<Vec<Point>>,
}

/// Edges that follow each other: a point, a line or a loop.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Chain {
    start: usize,
    end: usize,
    /// 0 for a point, 1 for a line, 2 for a loop.
    dimension: usize,
}

impl Region {
    /// Takes points, lines of two or more vertices, and a polygon.
    pub fn new(points: &[Point], lines: &[Vec<Point>], polygon: Polygon) -> Region {
        let mut region = Region::default();
        for &point in points {
            region.add_chain([[point, point]].into_iter(), 0);
        }
        for line in lines {
            region.add_chain(line.windows(2).map(|ends| [ends[0], ends[1]]), 1);
        }
        region.first_side = region.edges.len();
        for each in polygon.loops() {
            region.add_chain(each.oriented_edges(), 2);
        }
        region.contains_origin = polygon.contains_origin();
        region.polygon = polygon;
        region.tree = Tree::new(region.edges.iter().copied());
        region
    }

    fn add_chain(&mut self, edges: impl Iterator<Item = Edge>, dimension: usize) {
        let start = self.edges.len();
        self.edges.extend(edges);
        if self.edges.len() > start {
            self.chains.push(Chain {
                start,
                end: self.edges.len(),
                dimension,
            });
        }
    }

    /// Whether a point is in the polygon, as [`Polygon::contains`] has it. Only edges that the way
    /// there from [`ORIGIN`] may cross are looked at.
    pub fn contains(&self, point: Point) -> bool {
        let side_at = |number| (number >= self.first_side).then(|| self.edges[number]);
        self.contains_origin
            != (self.edges.len() > self.first_side
                && self.tree.is_crossed_oddly([ORIGIN, point], side_at))
    }

    /// The area of the polygon, on a sphere with the radius 1.
    pub fn area(&self) -> f64 {
        *self.area.get_or_init(|| self.polygon.area())
    }

    /// A box around all of the region, with the inside of its polygon.
    pub fn bounds(&self) -> &Bounds {
        self.bounds.get_or_init(|| {
            let edges = self.tree.bounds();
            if self.polygon.is_empty() {
                return edges;
            }
            let vertices = self.edges[self.first_side..].iter().map(|edge| edge[0]);
            Bounds::of_inside(edges, vertices, |point| self.contains(point))
        })
    }

    fn line_ends(&self) -> &[Point] {
        self.line_ends.get_or_init(|| self.find_line_ends())
    }

    /// The ends of the lines after they are cut where other than two of their edges meet. What
    /// starts and ends at the same point then has no end there.
    fn find_line_ends(&self) -> Vec<Point> {
        let is_line = |chain: &&Chain| chain.dimension == 1;
        let lines = || self.chains.iter().filter(is_line);
        let lines = || lines().map(|chain| &self.edges[chain.start..chain.end]);
        let mut vertices: Vec<Point> = lines().flatten().flatten().copied().collect();
        vertices.sort_unstable_by(compare);
        let is_cut = |vertex: Point| {
            let first = vertices.partition_point(|other| compare(other, &vertex).is_lt());
            let same = vertices[first..]
                .iter()
                .take_while(|&&other| other == vertex);
            same.count() != 2
        };
        let (mut ends, mut rings) = (Vec::new(), Vec::new());
        for line in lines() {
            let last = line.len() - 1;
            let first_cut = if line[0][0] == line[last][1] {
                line.iter().position(|edge| is_cut(edge[0])).unwrap_or(0)
            } else {
                0
            };
            let mut start = line[first_cut][0];
            for (at, edge) in line[first_cut..]
                .iter()
                .chain(&line[..first_cut])
                .enumerate()
            {
                if at == last || is_cut(edge[1]) {
                    if start == edge[1] {
                        rings.push(start);
                    } else {
                        ends.extend([start, edge[1]]);
                    }
                    start = edge[1];
                }
            }
        }
        ends.retain(|end| !rings.contains(end));
        ends.sort_unstable_by(compare);
        ends
    }

    /// The edges of all points, lines and loops; a point is an edge that ends where it starts.
    pub fn edges(&self) -> &[Edge] {
        &self.edges
    }

    /// The vertices of every point, line and loop with its dimension: 0 for a point, 1 for a line,
    /// and 2 for a loop, the first vertex of which is not there again at the end.
    pub fn chains(&self) -> impl Iterator<Item = (usize, Vec<Point>)> + '_ {
        self.chains.iter().map(|chain| {
            let edges = &self.edges[chain.start..chain.end];
            let end = edges.last().filter(|_| chain.dimension == 1);
            let vertices = edges.iter().map(|edge| edge[0]);
            let vertices = vertices.chain(end.map(|edge| edge[1]));
            (chain.dimension, vertices.collect())
        })
    }

    /// The first vertex of every point, line and loop.
    pub fn starts(&self) -> impl Iterator<Item = Point> + '_ {
        self.chains.iter().map(|chain| self.edges[chain.start][0])
    }

    /// The last vertex of every point, line and loop.
    pub fn ends(&self) -> impl Iterator<Item = Point> + '_ {
        self.chains.iter().map(|chain| self.edges[chain.end - 1][1])
    }

    /// Whether there is a polygon and also a point or a line.
    pub fn is_mixed(&self) -> bool {
        self.first_side > 0 && !self.polygon.is_empty()
    }

    /// The polygon.
    pub fn polygon(&self) -> &Polygon {
        &self.polygon
    }

    /// Whether there is nothing in the region.
    pub fn is_empty(&self) -> bool {
        self.edges.is_empty() && !self.polygon.is_full()
    }

    /// Finds the region's edges by where they are.
    pub fn tree(&self) -> &Tree {
        &self.tree
    }
}

/// What to keep of two regions.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Operation {
    /// What is in one of them or both.
    Union,
    /// What is in both.
    Intersection,
    /// What is in the first and not in the second.
    Difference,
    /// What is in one of them and not in both.
    SymmetricDifference,
}

/// Which parts of its boundary belong to a polygon.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PolygonModel {
    /// None.
    Open,
    /// Some, so that a point on the boundary between several polygons is in one of them.
    SemiOpen,
    /// All.
    Closed,
}

/// Which of its ends belong to a line.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LineModel {
    /// Neither. A line also ends where other than two edges of the lines of a region meet, but a
    /// line that ends where it starts has no ends.
    Open,
    /// The start.
    SemiOpen,
    /// Both.
    Closed,
}

/// How to treat the boundaries of regions.
#[derive(Debug, Clone, Copy)]
pub struct Boundaries {
    /// Which parts of its boundary belong to a polygon.
    pub polygons: PolygonModel,
    /// Which of its ends belong to a line.
    pub lines: LineModel,
}

/// The points, lines and polygon that an overlay gives. No two of the lines cross except at
/// their vertices.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Overlay {
    /// The points that are not on a line or on the edge of the polygon.
    pub points: Vec<Point>,
    /// The lines that are not on the edge of the polygon.
    pub lines: Vec<Vec<Point>>,
    /// The polygon.
    pub polygon: Polygon,
}

/// Combines two regions. Lines get a vertex wherever they cross.
///
/// # Errors
///
/// [`Unfinished`] if edges cross too often or `goes_on` says no.
pub fn overlay(
    operation: Operation,
    a: &Region,
    b: &Region,
    boundaries: Boundaries,
    snapping: Snapping,
    goes_on: GoesOn<'_>,
) -> Result<Overlay, Unfinished> {
    let mut output = ClippedEdges::default();
    Combination::new(a, b, boundaries, Some(&mut output)).run(operation, goes_on)?;
    let snapped = snap(&output.edges, &output.intersections, snapping, goes_on)?;
    let vertices = &snapped.vertices;
    let clipped = Clipper::new(vertices, &snapped.chains, &output).run();
    count(goes_on, 256 * vertices.len())?;
    let mut sets = InputSets::default();
    let mut dimension = 0;
    let graphs = clipped.map(|(edges, inputs)| {
        dimension += 1;
        Graph::new(edges, inputs, BEFORE_REDUCTION[dimension - 1], &mut sets)
    });
    count(goes_on, 256 * vertices.len())?;
    let is_full = || is_full(operation, a, b);
    Ok(assemble(graphs, vertices, &is_full, &mut sets))
}

/// Leaves out the vertices of a region that an edge can pass within `radius`, in radians, of. The
/// parts of a region stay on the same sides of each other, but those nearer than `radius` can
/// become one.
///
/// # Errors
///
/// [`Unfinished`] if `goes_on` says no.
pub fn simplified(
    region: &Region,
    radius: f64,
    goes_on: GoesOn<'_>,
) -> Result<Overlay, Unfinished> {
    let dimensions: Vec<usize> = region
        .chains
        .iter()
        .flat_map(|chain| (chain.start..chain.end).map(|_| chain.dimension))
        .collect();
    let mut sets = InputSets::default();
    let (vertices, links) = simplify(&region.edges, &dimensions, radius, &mut sets, goes_on)?;
    let mut options = BEFORE_REDUCTION.into_iter();
    let graphs = links.map(|(edges, inputs)| match options.next() {
        Some(options) => Graph::with_all_edges(&edges, &inputs, options, &mut sets),
        None => Graph::default(),
    });
    let is_full = || is_full(Operation::Union, region, &Region::default());
    Ok(assemble(graphs, &vertices, &is_full, &mut sets))
}

/// The polygon with the places that rings go around an odd number of times. The rings may cross
/// themselves and each other.
///
/// # Errors
///
/// [`Unfinished`] if edges cross too often or `goes_on` says no.
pub fn enclosed(
    edges: &[Edge],
    snapping: Snapping,
    goes_on: GoesOn<'_>,
) -> Result<Polygon, Unfinished> {
    let snapped = snap(edges, &[], snapping, goes_on)?;
    let mut links = Vec::new();
    let mut inputs = Vec::new();
    for (chain, input) in snapped.chains.iter().zip(0..) {
        links.extend(chain.windows(2).map(|ends| (ends[0], ends[1])));
        inputs.resize(links.len(), InputSet::One(input));
    }
    let mut sets = InputSets::default();
    let graph = Graph::new(links, inputs, UNDIRECTED_POLYGON_EDGES, &mut sets);
    Ok(graph.nested_polygon(&snapped.vertices, &sets))
}

fn assemble(
    graphs: [Graph; 3],
    vertices: &[Point],
    is_full: &dyn Fn() -> bool,
    sets: &mut InputSets,
) -> Overlay {
    let [points, lines, polygon] = reduce(graphs, vertices, is_full, sets);
    Overlay {
        points: points
            .edges
            .iter()
            .map(|&(vertex, _)| vertices[vertex as usize])
            .collect(),
        lines: lines.lines(vertices, sets),
        polygon: polygon.polygon(vertices, sets, is_full),
    }
}

/// Snaps edges as [`overlay`] does and returns the vertices that each of them then passes; only
/// one if it has shrunk to a point.
///
/// # Errors
///
/// [`Unfinished`] if edges cross too often or `goes_on` says no.
pub fn snap_edges(
    edges: &[Edge],
    snapping: Snapping,
    goes_on: GoesOn<'_>,
) -> Result<Vec<Vec<Point>>, Unfinished> {
    let snapped = snap(edges, &[], snapping, goes_on)?;
    let points = |chain: Vec<u32>| {
        let points = chain.into_iter().map(|at| snapped.vertices[at as usize]);
        points.collect()
    };
    Ok(snapped.chains.into_iter().map(points).collect())
}

/// Whether nothing is left of the combination of two regions, without the snapping that
/// [`overlay`] does.
///
/// # Errors
///
/// [`Unfinished`] if `goes_on` says no.
pub fn is_empty(
    operation: Operation,
    a: &Region,
    b: &Region,
    boundaries: Boundaries,
    goes_on: GoesOn<'_>,
) -> Result<bool, Unfinished> {
    let has_no_edges = Combination::new(a, b, boundaries, None).run(operation, goes_on)?;
    Ok(has_no_edges && !is_full(operation, a, b))
}

/// Whether a combination without any edges is the whole sphere. The regions' areas tell, as it
/// is otherwise empty.
fn is_full(operation: Operation, a: &Region, b: &Region) -> bool {
    const SPHERE: f64 = 4.0 * std::f64::consts::PI;
    let is_never = match operation {
        Operation::Union | Operation::SymmetricDifference => {
            a.polygon.is_empty() && b.polygon.is_empty()
        }
        Operation::Intersection => a.polygon.is_empty() || b.polygon.is_empty(),
        Operation::Difference => a.polygon.is_empty(),
    };
    if is_never {
        return false;
    }
    let (a, b) = (a.area(), b.area());
    let (least, most) = match operation {
        Operation::Union => (a.max(b), SPHERE.min(a + b)),
        Operation::Intersection => ((a + b - SPHERE).max(0.0), a.min(b)),
        Operation::Difference => ((a - b).max(0.0), a.min(SPHERE - b)),
        Operation::SymmetricDifference => ((a - b).abs(), SPHERE - (SPHERE - (a + b)).abs()),
    };
    least > SPHERE - most
}

/// The edges of a combination before they are cut where they cross.
#[derive(Debug, Default)]
struct ClippedEdges {
    edges: Vec<Edge>,
    /// 0 for a point, 1 for an edge of a line and 2 for one of a polygon.
    dimensions: Vec<usize>,
    /// Where edges of the two regions cross.
    intersections: Vec<Point>,
    /// What changes at each edge, by the edge's number.
    changes: Vec<(u32, Change)>,
}

/// What changes for the edges of a combination from one of them on.
#[derive(Debug, Clone, Copy)]
enum Change {
    /// Whether the start of the edge is in the combination.
    Inside(bool),
    /// Whether the other region's polygons count as their complement.
    InvertOther(bool),
    /// Whether the edges change their direction.
    Reverse(bool),
    /// This edge alone crosses the one with this number, from left to right or not.
    Crossing { edge: u32, left_to_right: bool },
}

/// An edge of one region that crosses one of the other or shares a vertex with it.
#[derive(Debug, Clone, Copy)]
struct Crossing {
    a: usize,
    b: usize,
    is_interior: bool,
    /// Whether the edge `b` crosses from the left of `a` to its right.
    left_to_right: bool,
    /// Whether the shared vertex counts as a crossing.
    is_vertex: bool,
}

impl Crossing {
    fn new(a: (usize, Edge), b: (usize, Edge), is_interior: bool) -> Crossing {
        Crossing {
            a: a.0,
            b: b.0,
            is_interior,
            left_to_right: is_interior && sign(a.1[0], a.1[1], b.1[0]) > 0,
            is_vertex: !is_interior && vertex_crossing(a.1, b.1),
        }
    }
}

/// Which of two regions an edge is from.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Side {
    A,
    B,
}

impl Side {
    fn other(self) -> Side {
        match self {
            Side::A => Side::B,
            Side::B => Side::A,
        }
    }
}

/// How a combination is made of an intersection: of the first region or its complement, with the
/// second or its complement, and then of the result or its complement.
#[derive(Debug, Clone, Copy)]
struct Inversions {
    this: bool,
    other: bool,
    result: bool,
}

struct Combination<'a> {
    a: &'a Region,
    b: &'a Region,
    boundaries: Boundaries,
    /// Without it only whether there is any edge matters.
    output: Option<&'a mut ClippedEdges>,
    /// The ends of the lines of both regions for [`LineModel::Open`].
    line_ends: [&'a [Point]; 2],
    crossings: Vec<Crossing>,
    /// The number in the output of each edge that others cross.
    numbers: [Vec<(usize, u32)>; 2],
    /// Which edge of the output is crossed by which one of a region, from left to right or not.
    pending: Vec<(u32, Side, usize, bool)>,
    /// Whether the last edge of the output ended inside.
    was_inside: bool,
    /// Which edges without area of the second region are inside the first one.
    degenerate_holes: Vec<(usize, bool)>,
}

/// Where the walk along a chain is.
struct Walk {
    side: Side,
    invert: Inversions,
    chain: Chain,
    /// Whether the point that the walk is at is in the combination.
    inside: bool,
    /// One more than the last edge whose end is in the output.
    emitted: Option<usize>,
}

/// What an edge of a region meets in the other one.
#[derive(Debug, Default)]
struct Matches {
    /// A line has the same edge.
    line: bool,
    /// A line contains the start, or the end.
    line_at_start: bool,
    line_at_end: bool,
    /// The polygon has a vertex at the start, or the end.
    polygon_at_start: bool,
    polygon_at_end: bool,
    /// The polygon's edge that is the same, goes the other way, or is a point at the start.
    same: Option<usize>,
    opposite: Option<usize>,
    point: Option<usize>,
    /// How often the polygon's boundary is crossed at the start, at the end and between them.
    crossings_at_start: usize,
    crossings_at_end: usize,
    interior_crossings: usize,
    /// The edges that are crossed, from left to right or not.
    crossed: Vec<(usize, bool)>,
}

/// The end of the walk over a region for which only whether the result is empty matters.
struct NotEmpty;

impl<'a> Combination<'a> {
    fn new(
        a: &'a Region,
        b: &'a Region,
        boundaries: Boundaries,
        output: Option<&'a mut ClippedEdges>,
    ) -> Combination<'a> {
        Combination {
            a,
            b,
            boundaries,
            output,
            line_ends: match boundaries.lines {
                LineModel::Open => [a.line_ends(), b.line_ends()],
                LineModel::SemiOpen | LineModel::Closed => Default::default(),
            },
            crossings: Vec::new(),
            numbers: [Vec::new(), Vec::new()],
            pending: Vec::new(),
            was_inside: false,
            degenerate_holes: Vec::new(),
        }
    }

    /// Puts the edges in the output; without one, returns whether there are none.
    fn run(&mut self, operation: Operation, goes_on: GoesOn<'_>) -> Result<bool, Unfinished> {
        let inversions = match operation {
            Operation::Union => &[(true, true, true)][..],
            Operation::Intersection => &[(false, false, false)],
            Operation::Difference => &[(false, true, false)],
            Operation::SymmetricDifference => &[(false, true, false), (true, false, false)],
        };
        let is_difference = matches!(
            operation,
            Operation::Difference | Operation::SymmetricDifference
        );
        if is_difference && self.a.edges == self.b.edges && self.a.chains == self.b.chains {
            return Ok(true);
        }
        self.find_crossings(goes_on)?;
        Ok(inversions
            .iter()
            .all(|&(a, b, result)| self.add_boundaries(a, b, result).is_ok()))
    }

    fn region(&self, side: Side) -> &'a Region {
        match side {
            Side::A => self.a,
            Side::B => self.b,
        }
    }

    fn find_crossings(&mut self, goes_on: GoesOn<'_>) -> Result<(), Unfinished> {
        let (a, b) = (self.a, self.b);
        let mut near = Vec::new();
        a.tree
            .visit(&b.tree.bounds(), &mut |number| near.push(number));
        near.sort_unstable();
        for number in near {
            let edge = a.edges[number];
            let before = self.crossings.len();
            b.tree.visit_along(edge, 0.0, &mut |other| {
                let other_edge = b.edges[other];
                let crossing = crossing_sign(edge, other_edge);
                if crossing < 0 {
                    return;
                }
                let found = Crossing::new((number, edge), (other, other_edge), crossing > 0);
                self.crossings.push(found);
                if crossing > 0
                    && let Some(output) = &mut self.output
                {
                    output.intersections.push(intersection(edge, other_edge));
                }
            });
            count(goes_on, 32 * (1 + self.crossings.len() - before))?;
            if (self.output.as_ref())
                .is_some_and(|output| output.intersections.len() > MOST_CROSSINGS)
            {
                return Err(Unfinished::Exhausted);
            }
        }
        Ok(())
    }

    fn add_boundaries(&mut self, a: bool, b: bool, result: bool) -> Result<(), NotEmpty> {
        for (side, this, other) in [(Side::A, a, b), (Side::B, b, a)] {
            let mut crossings = self.crossings.clone();
            if side == Side::B {
                for crossing in &mut crossings {
                    *crossing = Crossing {
                        a: crossing.b,
                        b: crossing.a,
                        left_to_right: !crossing.left_to_right,
                        is_vertex: !crossing.is_vertex,
                        ..*crossing
                    };
                }
            }
            sort_by_key(&mut crossings, |crossing| (crossing.a, crossing.b));
            let invert = Inversions {
                this,
                other,
                result,
            };
            self.add_boundary(side, invert, &crossings)?;
        }
        self.degenerate_holes.clear();
        let numbers = std::mem::take(&mut self.numbers);
        let pending = std::mem::take(&mut self.pending);
        if let Some(output) = &mut self.output {
            let [a_numbers, b_numbers] = numbers;
            for (at, side, edge, left_to_right) in pending {
                let numbers = match side {
                    Side::A => &a_numbers,
                    Side::B => &b_numbers,
                };
                // Every edge that is crossed by one of the output is in the output itself.
                let Ok(found) = numbers.binary_search_by_key(&edge, |&(edge, _)| edge) else {
                    debug_assert!(false, "a crossed edge is missing");
                    continue;
                };
                let change = Change::Crossing {
                    edge: numbers[found].1,
                    left_to_right,
                };
                output.changes.push((at, change));
            }
            sort_by_key(&mut output.changes, |&(edge, _)| edge);
        }
        Ok(())
    }

    fn change(&mut self, change: Change) {
        if let Some(output) = &mut self.output {
            output.changes.push((output.edges.len() as u32, change));
        }
    }

    /// Walks along the chains of one region.
    fn add_boundary(
        &mut self,
        side: Side,
        invert: Inversions,
        mut crossings: &[Crossing],
    ) -> Result<(), NotEmpty> {
        let region = self.region(side);
        let other = self.region(side.other());
        self.change(Change::Reverse(invert.this != invert.result));
        self.change(Change::InvertOther(invert.other));
        for &chain in &region.chains {
            let count = crossings
                .iter()
                .take_while(|crossing| crossing.a < chain.end)
                .count();
            let (mut here, rest) = crossings.split_at(count);
            crossings = rest;
            // Points and lines have no complement.
            if invert.this != invert.result && chain.dimension < 2 {
                continue;
            }
            let start = region.edges[chain.start][0];
            let mut walk = Walk {
                side,
                invert,
                chain,
                inside: other.contains(start) != invert.other,
                emitted: None,
            };
            let mut edge = chain.start;
            while edge < chain.end {
                if !walk.inside {
                    // Nothing happens before the next crossing.
                    match here.first() {
                        Some(crossing) => edge = crossing.a,
                        None => break,
                    }
                }
                let count = here
                    .iter()
                    .take_while(|crossing| crossing.a == edge)
                    .count();
                let (at_edge, rest) = here.split_at(count);
                here = rest;
                match chain.dimension {
                    0 => self.add_point(&walk, edge, at_edge)?,
                    1 => self.add_line_edge(&mut walk, edge, at_edge)?,
                    _ => self.add_polygon_edge(&mut walk, edge, at_edge)?,
                }
                edge += 1;
            }
        }
        Ok(())
    }

    fn put_point(&mut self, point: Point, dimension: usize) -> Result<(), NotEmpty> {
        if !self.was_inside {
            self.change(Change::Inside(true));
        }
        let output = self.output.as_mut().ok_or(NotEmpty)?;
        output.edges.push([point, point]);
        output.dimensions.push(dimension);
        self.was_inside = true;
        Ok(())
    }

    fn put_edge(
        &mut self,
        walk: &mut Walk,
        (number, edge): (usize, Edge),
        crossed: &[(usize, bool)],
        interior_crossings: usize,
    ) -> Result<(), NotEmpty> {
        let Some(output) = &mut self.output else {
            return Err(NotEmpty);
        };
        let at = output.edges.len() as u32;
        if interior_crossings > 0 {
            let other = walk.side.other();
            let crossed = crossed
                .iter()
                .map(|&(edge, left_to_right)| (at, other, edge, left_to_right));
            self.pending.extend(crossed);
            self.numbers[walk.side as usize].push((number, at));
        }
        if walk.inside != self.was_inside {
            output.changes.push((at, Change::Inside(walk.inside)));
        }
        output.edges.push(edge);
        output.dimensions.push(walk.chain.dimension);
        walk.inside ^= interior_crossings % 2 == 1;
        self.was_inside = walk.inside;
        Ok(())
    }

    fn add_point(
        &mut self,
        walk: &Walk,
        number: usize,
        crossings: &[Crossing],
    ) -> Result<(), NotEmpty> {
        let region = self.region(walk.side);
        let point = region.edges[number][0];
        let is_union = walk.invert.other && walk.invert.result;
        let mut contained = walk.inside != walk.invert.other;
        let (mut at_point, mut at_line, mut at_polygon) = (false, false, false);
        for crossing in crossings {
            match self.other_dimension(walk.side, crossing.b) {
                0 => at_point = true,
                1 => at_line |= self.line_contains(walk.side, crossing.b, point, true),
                _ => at_polygon = true,
            }
        }
        if at_polygon && self.boundaries.polygons != PolygonModel::SemiOpen {
            contained = self.boundaries.polygons == PolygonModel::Closed;
        }
        if at_line || (at_point && !is_union) {
            contained = true;
        }
        if contained == walk.invert.other {
            return Ok(());
        }
        self.put_point(point, 0)
    }

    fn is_line_end(&self, side: Side, vertex: Point) -> bool {
        let found = self.line_ends[side as usize].binary_search_by(|end| compare(end, &vertex));
        found.is_ok()
    }

    fn other_chain(&self, side: Side, edge: usize) -> Chain {
        let chains = &self.region(side.other()).chains;
        chains[chains.partition_point(|chain| chain.end <= edge)]
    }

    fn other_dimension(&self, side: Side, edge: usize) -> usize {
        self.other_chain(side, edge).dimension
    }

    /// Whether the line of an edge of the other region contains one of the edge's ends.
    fn line_contains(&self, side: Side, edge: usize, end: Point, by_point: bool) -> bool {
        let other = self.region(side.other());
        match self.boundaries.lines {
            LineModel::Closed => true,
            LineModel::Open => !self.is_line_end(side.other(), end),
            LineModel::SemiOpen => {
                let chain = self.other_chain(side, edge);
                let [from, to] = other.edges[edge];
                let is_last = edge + 1 == chain.end && end == to;
                !(is_last && (by_point || edge > chain.start || end != from))
            }
        }
    }

    fn matches(&self, walk: &Walk, [a0, a1]: Edge, crossings: &[Crossing]) -> Matches {
        let mut matches = Matches::default();
        let dimension = walk.chain.dimension;
        for crossing in crossings {
            let other_dimension = self.other_dimension(walk.side, crossing.b);
            let [b0, b1] = self.region(walk.side.other()).edges[crossing.b];
            if other_dimension == 0 {
                continue;
            }
            if crossing.is_interior {
                // Lines do not cut polygons, and what is not in the result cuts nothing.
                if dimension <= other_dimension
                    && !(walk.invert.other != walk.invert.result && other_dimension == 1)
                {
                    matches.crossed.push((crossing.b, crossing.left_to_right));
                }
                matches.interior_crossings += if other_dimension == 1 { 2 } else { 1 };
                continue;
            }
            let (at_start, at_end) = (a0 == b0 || a0 == b1, a1 == b0 || a1 == b1);
            if other_dimension == 1 {
                if dimension == 2 {
                    continue;
                }
                let contains = |end: Point| self.line_contains(walk.side, crossing.b, end, false);
                matches.line |= [a0, a1] == [b0, b1] || [a0, a1] == [b1, b0];
                matches.line_at_start |= at_start && contains(a0);
                matches.line_at_end |= at_end && contains(a1);
                continue;
            }
            if a0 == a1 || b0 == b1 {
                if a0 == b0 && a0 == b1 {
                    matches.point = Some(crossing.b);
                }
            } else if a0 == b0 && a1 == b1 {
                matches.crossings_at_start += 1;
                matches.same = Some(crossing.b);
            } else if a0 == b1 && a1 == b0 {
                matches.crossings_at_start += 1;
                matches.opposite = Some(crossing.b);
            } else if crossing.is_vertex {
                if at_start {
                    matches.crossings_at_start += 1;
                } else {
                    matches.crossings_at_end += 1;
                }
            }
            matches.polygon_at_start |= at_start;
            matches.polygon_at_end |= at_end;
        }
        matches
    }

    /// Whether the start or the end of an edge of a line is in the combination.
    fn is_line_vertex_inside(&self, walk: &Walk, at_line: bool, at_polygon: bool) -> bool {
        let is_union = walk.invert.other && walk.invert.result;
        let contained = if at_line && !is_union {
            true
        } else if at_polygon && self.boundaries.polygons != PolygonModel::SemiOpen {
            self.boundaries.polygons == PolygonModel::Closed
        } else {
            walk.inside != walk.invert.other
        };
        contained != walk.invert.other
    }

    fn is_line_edge_inside(&self, walk: &Walk, matches: &Matches, is_point: bool) -> bool {
        let is_union = walk.invert.other && walk.invert.result;
        let model = self.boundaries.polygons;
        let mut contained = walk.inside != walk.invert.other;
        if matches.line && !is_union {
            contained = true;
        } else if is_point {
            if model != PolygonModel::SemiOpen && matches.polygon_at_start {
                contained = model == PolygonModel::Closed;
            }
            if matches.line_at_start && !is_union {
                contained = true;
            }
        } else if matches.same.is_some() {
            if !(model == PolygonModel::SemiOpen && matches.opposite.is_some()) {
                contained = model != PolygonModel::Open;
            }
        } else if matches.opposite.is_some() {
            contained = model == PolygonModel::Closed;
        }
        contained != walk.invert.other
    }

    fn add_line_edge(
        &mut self,
        walk: &mut Walk,
        number: usize,
        crossings: &[Crossing],
    ) -> Result<(), NotEmpty> {
        let edge = self.region(walk.side).edges[number];
        let mut matches = self.matches(walk, edge, crossings);
        let model = self.boundaries.lines;
        let start_inside =
            self.is_line_vertex_inside(walk, matches.line_at_start, matches.polygon_at_start);
        let is_point = edge[0] == edge[1];
        walk.inside ^= matches.crossings_at_start % 2 == 1;
        if walk.inside != self.is_line_edge_inside(walk, &matches, is_point) {
            walk.inside = !walk.inside;
            matches.crossings_at_end += 1;
        }
        let has_start = model != LineModel::Open || !self.is_line_end(walk.side, edge[0]);
        let is_start_isolated = !walk.inside && walk.emitted.is_none_or(|end| end < number);
        if is_start_isolated && !is_point && has_start && start_inside {
            self.put_point(edge[0], 1)?;
        }
        if walk.inside || matches.interior_crossings > 0 {
            self.put_edge(
                walk,
                (number, edge),
                &matches.crossed,
                matches.interior_crossings,
            )?;
        }
        if walk.inside {
            walk.emitted = Some(number + 1);
        }
        walk.inside ^= matches.crossings_at_end % 2 == 1;
        let is_end_isolated =
            number + 1 == walk.chain.end && walk.emitted.is_none_or(|end| end <= number);
        if !is_point
            && is_end_isolated
            && model == LineModel::Closed
            && self.is_line_vertex_inside(walk, matches.line_at_end, matches.polygon_at_end)
        {
            self.put_point(edge[1], 1)?;
        }
        Ok(())
    }

    fn degenerate_hole(&self, edge: usize) -> Option<bool> {
        let found = self
            .degenerate_holes
            .iter()
            .rev()
            .find(|&&(other, _)| other == edge)?;
        Some(found.1)
    }

    fn add_polygon_edge(
        &mut self,
        walk: &mut Walk,
        number: usize,
        crossings: &[Crossing],
    ) -> Result<(), NotEmpty> {
        // An edge that both regions have is added for the second one.
        let has_shared = walk.side == Side::B;
        let model = self.boundaries.polygons;
        let invert = walk.invert;
        let create_degenerate = (model == PolygonModel::Closed && !invert.this && !invert.other)
            || (model == PolygonModel::Open && invert.this && invert.other);
        let keep_degenerate = model == PolygonModel::Open && invert.other;
        let keep_other_degenerate = model == PolygonModel::Open && invert.this;
        let edge = self.region(walk.side).edges[number];
        let mut matches = self.matches(walk, edge, crossings);
        if invert.this != invert.other {
            std::mem::swap(&mut matches.same, &mut matches.opposite);
        }
        let is_point = edge[0] == edge[1];
        if !has_shared {
            if let Some(other) = matches.point {
                self.degenerate_holes.push((other, walk.inside));
                if is_point {
                    return Ok(());
                }
            }
            if model != PolygonModel::SemiOpen && is_point && matches.polygon_at_start {
                return Ok(());
            }
        }
        walk.inside ^= matches.crossings_at_start % 2 == 1;
        if !has_shared && (matches.same.is_some() || matches.opposite.is_some()) {
            if let (Some(same), Some(opposite)) = (matches.same, matches.opposite) {
                self.degenerate_holes.push((same, walk.inside));
                self.degenerate_holes.push((opposite, walk.inside));
            }
            walk.inside ^= matches.crossings_at_end % 2 == 1;
            return Ok(());
        }
        let is_hole_of_other = matches.same.is_some() && matches.opposite.is_some() && walk.inside;
        let was_inside = walk.inside;
        let hole = self.degenerate_hole(number);
        if is_point {
            if let Some(other) = matches.point {
                walk.inside = create_degenerate
                    || keep_degenerate
                    || Some(walk.inside) == self.degenerate_hole(other);
            } else if matches.polygon_at_start && model != PolygonModel::SemiOpen {
                walk.inside = create_degenerate || keep_degenerate;
            }
        } else if matches.same.is_some() {
            if let Some(hole) = hole {
                walk.inside = create_degenerate
                    || keep_degenerate
                    || (matches.opposite.is_none() || walk.inside) == hole;
            } else if matches.opposite.is_none() || create_degenerate || keep_other_degenerate {
                walk.inside = true;
            }
        } else if matches.opposite.is_some() {
            walk.inside = match hole {
                Some(hole) => (create_degenerate || keep_degenerate) && !hole,
                None => create_degenerate,
            };
        }
        if walk.inside != was_inside {
            matches.crossings_at_end += 1;
        }
        if has_shared
            && matches.polygon_at_start
            && !walk.inside
            && (create_degenerate || (keep_other_degenerate && matches.point.is_some()))
        {
            self.put_point(edge[0], 2)?;
        }
        if let Some(opposite) = matches.opposite
            && (create_degenerate || keep_other_degenerate)
            && hole.is_none()
            && !is_hole_of_other
        {
            self.put_edge(walk, (opposite, [edge[1], edge[0]]), &[], 0)?;
        }
        if walk.inside || matches.interior_crossings > 0 {
            self.put_edge(
                walk,
                (number, edge),
                &matches.crossed,
                matches.interior_crossings,
            )?;
        }
        walk.inside ^= matches.crossings_at_end % 2 == 1;
        Ok(())
    }
}

/// Cuts snapped edges where they cross, and keeps the parts that are inside.
struct Clipper<'a> {
    vertices: &'a [Point],
    chains: &'a [Vec<u32>],
    input: &'a ClippedEdges,
    /// The number of the first piece of each input edge.
    first_piece: Vec<u32>,
    result: [(Vec<Link>, Vec<InputSet>); 3],
}

/// A piece of an edge `b` at a vertex of an edge `a`.
struct Piece {
    /// The place of the piece among those of all edges.
    rank: i64,
    a_index: usize,
    is_outgoing: bool,
    other: u32,
}

impl Piece {
    fn vertex_rank(&self) -> i64 {
        self.rank + i64::from(!self.is_outgoing)
    }
}

impl<'a> Clipper<'a> {
    fn new(vertices: &'a [Point], chains: &'a [Vec<u32>], input: &'a ClippedEdges) -> Self {
        let first_piece = chains
            .iter()
            .scan(0, |next, chain| {
                let first = *next;
                *next += chain.len().saturating_sub(1).max(1) as u32;
                Some(first)
            })
            .collect();
        Clipper {
            vertices,
            chains,
            input,
            first_piece,
            result: Default::default(),
        }
    }

    fn add(&mut self, edge: Link, input: usize) {
        let (edges, inputs) = &mut self.result[self.input.dimensions[input]];
        edges.push(edge);
        inputs.push(InputSet::One(input as u32));
    }

    fn run(mut self) -> [(Vec<Link>, Vec<InputSet>); 3] {
        let mut changes = self.input.changes.iter().peekable();
        let (mut inside, mut invert_other, mut reverse) = (false, false, false);
        // For each vertex, its place in the chain of the current edge.
        let mut places: Vec<Option<usize>> = vec![None; self.vertices.len()];
        for (a, chain) in self.chains.iter().enumerate() {
            let mut crossed: Vec<(u32, bool)> = Vec::new();
            while let Some((_, change)) = changes.next_if(|(edge, _)| *edge as usize == a) {
                match *change {
                    Change::Inside(value) => inside = value,
                    Change::InvertOther(value) => invert_other = value,
                    Change::Reverse(value) => reverse = value,
                    Change::Crossing {
                        edge,
                        left_to_right,
                    } => crossed.push((edge, left_to_right)),
                }
            }
            let is_point = chain.len() < 2;
            if let [vertex] = chain[..] {
                inside ^= crossed.len() % 2 == 1;
                self.add((vertex, vertex), a);
            }
            if is_point {
                continue;
            }
            if crossed.is_empty() {
                if inside {
                    for ends in chain.windows(2) {
                        let (from, to) = (ends[0], ends[1]);
                        self.add(if reverse { (to, from) } else { (from, to) }, a);
                    }
                }
                continue;
            }
            for (place, &vertex) in chain.iter().enumerate() {
                places[vertex as usize] = Some(place);
            }
            let mut crossings = vec![0; chain.len()];
            let mut is_isolated = vec![false; chain.len()];
            for (b, left_to_right) in crossed {
                let pieces = self.pieces(b as usize, &places);
                let Some(at) = self.crossed_vertex(chain, &pieces, left_to_right) else {
                    debug_assert!(false, "snapped edges do not meet where they crossed");
                    continue;
                };
                is_isolated[at] = true;
                if self.input.dimensions[b as usize] != 1 {
                    crossings[at] += if left_to_right == invert_other { -1 } else { 1 };
                }
            }
            for &vertex in chain {
                places[vertex as usize] = None;
            }
            let mut multiplicity = i32::from(inside) + crossings[0];
            for (at, ends) in chain.windows(2).enumerate() {
                if multiplicity != 0 {
                    is_isolated[at] = false;
                    is_isolated[at + 1] = false;
                }
                let (from, to) = (ends[0], ends[1]);
                let is_forward = (multiplicity > 0) != reverse;
                for _ in 0..multiplicity.abs() {
                    self.add(if is_forward { (from, to) } else { (to, from) }, a);
                }
                multiplicity += crossings[at + 1];
            }
            inside = multiplicity != 0;
            if self.input.dimensions[a] != 0 {
                for (&vertex, _) in chain.iter().zip(is_isolated).filter(|(_, is)| *is) {
                    self.add((vertex, vertex), a);
                }
            }
        }
        self.result
    }

    /// The pieces of the edge `b` that meet the current edge, by the place where they do.
    fn pieces(&self, b: usize, places: &[Option<usize>]) -> Vec<Piece> {
        let chain = &self.chains[b];
        let first = i64::from(self.first_piece[b]);
        let last = chain.len() - 1;
        let mut pieces = Vec::new();
        for (at, &vertex) in chain.iter().enumerate() {
            let Some(a_index) = places[vertex as usize] else {
                continue;
            };
            let mut push = |rank, is_outgoing, other| {
                pieces.push(Piece {
                    rank,
                    a_index,
                    is_outgoing,
                    other,
                });
            };
            if last == 0 {
                push(first, false, vertex);
                push(first, true, vertex);
                continue;
            }
            if at > 0 {
                push(first + at as i64 - 1, false, chain[at - 1]);
            }
            if at < last {
                push(first + at as i64, true, chain[at + 1]);
            }
        }
        sort_by_key(&mut pieces, |piece| (piece.a_index, piece.is_outgoing));
        pieces
    }

    /// The place in the chain `a` where another edge changes to its other side.
    fn crossed_vertex(&self, a: &[u32], pieces: &[Piece], left_to_right: bool) -> Option<usize> {
        let (first, last) = (pieces.first()?, pieces.last()?);
        if first.a_index == last.a_index {
            return Some(first.a_index);
        }
        let end = a.len() - 1;
        let is_reversed = first.vertex_rank() > last.vertex_rank();
        // The ranks of the vertices where the crossing can be.
        let (mut low, mut high) = (-1, i64::MAX);
        // The pieces at the ends of `a` of a part of the edge that connects these ends.
        let (mut from, mut to) = (None, None);
        for piece in pieces {
            if piece.a_index == 0 {
                if piece.is_outgoing != is_reversed && piece.other != a[1] {
                    from = Some(piece);
                }
            } else if piece.a_index == end {
                if piece.is_outgoing == is_reversed && piece.other != a[end - 1] {
                    to = Some(piece);
                }
            } else {
                let (before, after) = (a[piece.a_index - 1], a[piece.a_index + 1]);
                if piece.other == before || piece.other == after {
                    continue;
                }
                let on_left = ordered_ccw(
                    self.vertices[after as usize],
                    self.vertices[piece.other as usize],
                    self.vertices[before as usize],
                    self.vertices[a[piece.a_index] as usize],
                );
                if left_to_right == on_left {
                    low = low.max(piece.rank + 1);
                } else {
                    high = high.min(piece.rank);
                }
            }
        }
        if let (Some(from), Some(to)) = (from, to) {
            let (from, to) = if is_reversed { (to, from) } else { (from, to) };
            let has_interior_vertex = pieces.iter().any(|piece| {
                piece.a_index > 0
                    && piece.a_index < end
                    && (from.rank..=to.rank).contains(&piece.rank)
            });
            if !has_interior_vertex {
                if left_to_right == self.is_on_left(a, from, to) {
                    low = low.max(to.rank + 1);
                } else {
                    high = high.min(from.rank);
                }
            }
        }
        pieces
            .iter()
            .filter(|piece| (low..=high).contains(&piece.vertex_rank()))
            .map(|piece| piece.a_index)
            .min_by_key(|&at| a[at])
    }

    /// Whether the part of an edge from one piece to another, which connects the ends of the
    /// chain `a`, is to its left.
    fn is_on_left(&self, a: &[u32], from: &Piece, to: &Piece) -> bool {
        let input = self
            .first_piece
            .partition_point(|&first| i64::from(first) <= from.rank)
            - 1;
        let chain = &self.chains[input];
        let first = i64::from(self.first_piece[input]);
        let between = &chain[(from.rank - first) as usize + 1..=(to.rank - first) as usize];
        let end = chain[(to.rank - first) as usize + 1];
        let mut around: Vec<u32> = between.to_vec();
        if end != a[0] {
            around.reverse();
        }
        around.extend(a);
        around.extend_from_within(..2);
        let sum = around.windows(3).fold(0.0, |sum, corner| {
            let [x, y, z] = [corner[0], corner[1], corner[2]].map(|at| self.vertices[at as usize]);
            sum + turn_angle(x, y, z)
        });
        sum > 0.0
    }
}
