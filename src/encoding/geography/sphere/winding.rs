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

//! The polygon of what closed paths go around.

use super::builder::{Snapping, snap};
use super::crossing::{Crosser, angle_contains_vertex};
use super::graph::{
    Degenerate, Graph, GraphOptions, InputSet, InputSets, Link, Opposite, POLYGON_EDGES,
};
use super::limits::{GoesOn, Unfinished, count};
use super::polygon::Polygon;
use super::tree::Tree;
use super::{Edge, Point};

/// How often the paths go around a point, for one point after the other.
struct Windings<'a> {
    vertices: &'a [Point],
    links: &'a [Link],
    tree: Tree,
    /// The last point and how often the paths go around it.
    point: Point,
    winding: i32,
}

impl Windings<'_> {
    fn at(&mut self, point: Point) -> i32 {
        let way = [self.point, point];
        let mut crossed = 0;
        self.tree.visit_along(way, 0.0, &mut |link| {
            let (from, to) = self.links[link];
            let [from, to] = [from, to].map(|vertex| self.vertices[vertex as usize]);
            crossed += Crosser::new(way, from).signed_edge_or_vertex_crossing(to);
        });
        self.point = point;
        self.winding += crossed;
        self.winding
    }
}

/// The polygon of the points that `paths`, which are closed, go around counterclockwise more
/// often than clockwise. They go around the point `reference` as often as `winding` says. `None`
/// if snapping moves this point or a path to it; another point then has to be the reference.
pub(super) fn wound_around(
    paths: &[Vec<Point>],
    (reference, winding): (Point, i32),
    snapping: Snapping,
    goes_on: GoesOn<'_>,
) -> Result<Option<Polygon>, Unfinished> {
    let mut edges: Vec<Edge> = Vec::with_capacity(paths.iter().map(Vec::len).sum::<usize>() + 1);
    for path in paths {
        let next = path.iter().skip(1).chain(path.first());
        edges.extend(path.iter().zip(next).map(|(&from, &to)| [from, to]));
    }
    edges.push([reference, reference]);
    let snapped = snap(&edges, &[], snapping, goes_on)?;
    let vertices = &snapped.vertices;
    let Some((&[site], chains)) = snapped
        .chains
        .split_last()
        .map(|(reference, chains)| (&reference[..], chains))
    else {
        return Ok(None);
    };
    if vertices[site as usize] != reference || chains.iter().any(|chain| chain.contains(&site)) {
        return Ok(None);
    }
    let (mut links, mut inputs): (Vec<Link>, Vec<InputSet>) = Default::default();
    for (input, chain) in chains.iter().enumerate() {
        match chain[..] {
            [vertex] => links.push((vertex, vertex)),
            _ => links.extend(chain.windows(2).map(|ends| (ends[0], ends[1]))),
        }
        inputs.resize(links.len(), InputSet::One(input as u32));
    }
    let ends = |&(from, to): &Link| [from, to].map(|vertex| vertices[vertex as usize]);
    let mut windings = Windings {
        vertices,
        links: &links,
        tree: Tree::new(links.iter().map(ends)),
        point: reference,
        winding,
    };
    count(goes_on, 256 * links.len())?;
    let mut sets = InputSets::default();
    let both_ways = GraphOptions {
        undirected: false,
        degenerate: Degenerate::KeepIsolated,
        merge_duplicates: true,
        opposite: Opposite::Create,
    };
    let graph = Graph::with_all_edges(&links, &inputs, both_ways, &mut sets);
    count(goes_on, 256 * links.len())?;
    let (edges, inputs) = boundary(&graph, vertices, &sets, &mut windings);
    let graph = Graph::with_all_edges(&edges, &inputs, POLYGON_EDGES, &mut sets);
    Ok(Some(
        graph.polygon(vertices, &sets, &|| windings.winding > 0),
    ))
}

/// The edges of a graph with a point to the left that the paths go around and one to the right
/// that they do not go around.
fn boundary(
    graph: &Graph,
    vertices: &[Point],
    sets: &InputSets,
    windings: &mut Windings<'_>,
) -> (Vec<Link>, Vec<InputSet>) {
    let mut found: (Vec<Link>, Vec<InputSet>) = Default::default();
    let opposite = graph.incoming();
    let mut next = graph.left_turns(vertices);
    let mut left_windings = vec![0; graph.edges.len()];
    let mut open: Vec<usize> = Vec::new();
    for start in 0..graph.edges.len() {
        if next[start].is_none() {
            continue;
        }
        // The edges that hang together get their windings from one of them.
        let vertex = graph.edges[start].1;
        let first = edge_around(graph, vertices, &next, &opposite, start);
        left_windings[first] = windings.at(vertices[vertex as usize]);
        open.push(first);
        while let Some(mut edge) = open.pop() {
            let winding = left_windings[edge];
            while let Some(following) = next[edge].take() {
                let other = opposite[edge] as usize;
                let [here, there] =
                    [edge, other].map(|edge| sets.members(&graph.inputs[edge]).len() as i32);
                let right_winding = winding - here + there;
                if winding > 0 && right_winding <= 0 {
                    found.0.push(graph.edges[edge]);
                    found.1.push(graph.inputs[edge]);
                }
                if next[other].is_some() {
                    left_windings[other] = right_winding;
                    open.push(other);
                }
                edge = following as usize;
            }
        }
    }
    found
}

/// Of the edges that end where `start` does, the one whose left side the vertex itself counts to.
fn edge_around(
    graph: &Graph,
    vertices: &[Point],
    next: &[Option<u32>],
    opposite: &[u32],
    start: usize,
) -> usize {
    let (from, vertex) = graph.edges[start];
    if from == vertex {
        return start;
    }
    let mut edge = start;
    while let Some(out) = next[edge] {
        let (from, to) = (graph.edges[edge].0, graph.edges[out as usize].1);
        let [a, b, c] = [from, vertex, to].map(|vertex| vertices[vertex as usize]);
        if from == to || angle_contains_vertex(a, b, c) {
            return edge;
        }
        edge = opposite[out as usize] as usize;
        if edge == start {
            break;
        }
    }
    edge
}
