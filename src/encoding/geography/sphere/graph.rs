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
//! The graph that snapped edges form: which of them to keep where several lie on each other, and
//! the lines and loops they join up to.

use std::cmp::Ordering;

use super::Point;
use super::crossing::Crosser;
use super::polygon::{Loop, Polygon, VertexEdges};
use super::predicates::ordered_ccw;
use crate::stable_sort::{sort_by, sort_by_key};

/// An edge from one vertex to another, by their numbers.
pub(super) type Link = (u32, u32);

pub(super) fn reversed((from, to): Link) -> Link {
    (to, from)
}

/// The number of the input that an edge without one has; larger than all others.
const NO_INPUT: u32 = u32::MAX;

/// Which input edges an edge comes from: a place in [`InputSets`], or for a single one its
/// number.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) enum InputSet {
    None,
    One(u32),
    Many { start: u32, end: u32 },
}

/// The sets of more than one input edge.
#[derive(Debug, Default)]
pub(super) struct InputSets(Vec<u32>);

impl InputSets {
    pub(super) fn members<'a>(&'a self, set: &'a InputSet) -> &'a [u32] {
        match set {
            InputSet::None => &[],
            InputSet::One(input) => std::slice::from_ref(input),
            InputSet::Many { start, end } => &self.0[*start as usize..*end as usize],
        }
    }

    fn least(&self, set: InputSet) -> u32 {
        self.members(&set).first().copied().unwrap_or(NO_INPUT)
    }

    pub(super) fn union(&mut self, sets: impl Iterator<Item = InputSet>) -> InputSet {
        let mut members: Vec<u32> = Vec::new();
        for set in sets {
            members.extend(self.members(&set));
        }
        members.sort_unstable();
        members.dedup();
        match members[..] {
            [] => InputSet::None,
            [input] => InputSet::One(input),
            _ => {
                let start = self.0.len() as u32;
                self.0.extend(members);
                InputSet::Many {
                    start,
                    end: self.0.len() as u32,
                }
            }
        }
    }
}

/// What becomes of edges from a vertex to itself.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) enum Degenerate {
    Discard,
    /// Kept where no other edge has the vertex.
    KeepIsolated,
    Keep,
}

/// What becomes of two edges that go opposite ways between the same vertices.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) enum Opposite {
    Discard,
    /// One pair is kept if there is no other edge between the vertices.
    KeepIsolated,
    Keep,
    /// Every edge gets one that goes the other way if it has none.
    Create,
}

/// Which edges a graph keeps.
#[derive(Debug, Clone, Copy)]
pub(super) struct GraphOptions {
    /// Whether each edge comes with one that goes the other way, and the two are one edge.
    pub(super) undirected: bool,
    pub(super) degenerate: Degenerate,
    pub(super) merge_duplicates: bool,
    pub(super) opposite: Opposite,
}

/// Edges in the order of their vertices.
#[derive(Debug, Default)]
pub(super) struct Graph {
    pub(super) undirected: bool,
    pub(super) edges: Vec<Link>,
    pub(super) inputs: Vec<InputSet>,
}

/// For each vertex, a range of edges.
pub(super) struct Incidence {
    begins: Vec<u32>,
}

impl Incidence {
    pub(super) fn new(vertices: usize, sorted: impl Iterator<Item = u32>) -> Incidence {
        let mut begins = vec![0; vertices + 1];
        for vertex in sorted {
            begins[vertex as usize + 1] += 1;
        }
        for at in 0..vertices {
            begins[at + 1] += begins[at];
        }
        Incidence { begins }
    }

    pub(super) fn of(&self, vertex: u32) -> std::ops::Range<usize> {
        self.begins[vertex as usize] as usize..self.begins[vertex as usize + 1] as usize
    }
}

/// The numbers of the edges by the first vertex of their `key`, then by the second one, then by
/// their own number.
fn sorted_edges(edges: &[Link], key: impl Fn(Link) -> Link) -> Vec<u32> {
    let vertices = edges.iter().map(|&(from, to)| from.max(to) as usize + 1);
    let mut order = by_vertex(0..edges.len() as u32, vertices.clone().max(), |edge| {
        key(edges[edge as usize]).1
    });
    order = by_vertex(order.into_iter(), vertices.max(), |edge| {
        key(edges[edge as usize]).0
    });
    order
}

/// Edges by the number of a vertex, which is less than `vertices`; the order of those with the same
/// one stays.
fn by_vertex(
    edges: impl ExactSizeIterator<Item = u32> + Clone,
    vertices: Option<usize>,
    vertex_of: impl Fn(u32) -> u32,
) -> Vec<u32> {
    // Where the next edge of each vertex goes.
    let mut next = vec![0; vertices.unwrap_or(0) + 1];
    for edge in edges.clone() {
        next[vertex_of(edge) as usize + 1] += 1;
    }
    for vertex in 1..next.len() {
        next[vertex] += next[vertex - 1];
    }
    let mut sorted = vec![0; edges.len()];
    for edge in edges {
        let place = &mut next[vertex_of(edge) as usize];
        sorted[*place as usize] = edge;
        *place += 1;
    }
    sorted
}

impl Graph {
    /// Keeps the edges that `options` say. Of an undirected graph, `edges` has each edge once.
    pub(super) fn new(
        mut edges: Vec<Link>,
        mut inputs: Vec<InputSet>,
        options: GraphOptions,
        sets: &mut InputSets,
    ) -> Graph {
        if options.undirected {
            edges.extend_from_within(..);
            let count = inputs.len();
            for edge in &mut edges[count..] {
                *edge = reversed(*edge);
            }
            inputs.resize(2 * count, InputSet::None);
        }
        Graph::with_all_edges(&edges, &inputs, options, sets)
    }

    /// [`Graph::new`] for edges that already have the ones that go the other way.
    pub(super) fn with_all_edges(
        edges: &[Link],
        inputs: &[InputSet],
        options: GraphOptions,
        sets: &mut InputSets,
    ) -> Graph {
        let outgoing = sorted_edges(edges, |edge| edge);
        let incoming = sorted_edges(edges, reversed);
        let out_edge = |at: usize| outgoing.get(at).map(|&edge| edges[edge as usize]);
        let in_edge = |at: usize| incoming.get(at).map(|&edge| reversed(edges[edge as usize]));
        let mut graph = Graph {
            undirected: options.undirected,
            edges: Vec::with_capacity(edges.len()),
            inputs: Vec::with_capacity(edges.len()),
        };
        let (mut out, mut into) = (0, 0);
        loop {
            let edge = match (out_edge(out), in_edge(into)) {
                (Some(a), Some(b)) => a.min(b),
                (Some(edge), None) | (None, Some(edge)) => edge,
                (None, None) => break,
            };
            let (out_begin, in_begin) = (out, into);
            while out_edge(out) == Some(edge) {
                out += 1;
            }
            while in_edge(into) == Some(edge) {
                into += 1;
            }
            let (out_count, in_count) = (out - out_begin, into - in_begin);
            let count = if edge.0 == edge.1 {
                let is_isolated = || {
                    let starts_here = |other: Option<Link>| other.is_some_and(|e| e.0 == edge.0);
                    !starts_here(out_begin.checked_sub(1).and_then(out_edge))
                        && !starts_here(out_edge(out))
                        && !starts_here(in_begin.checked_sub(1).and_then(in_edge))
                        && !starts_here(in_edge(into))
                };
                match options.degenerate {
                    Degenerate::Discard => continue,
                    Degenerate::KeepIsolated if !is_isolated() => continue,
                    Degenerate::KeepIsolated => 1 + usize::from(options.undirected),
                    Degenerate::Keep if options.merge_duplicates => {
                        1 + usize::from(options.undirected)
                    }
                    Degenerate::Keep => {
                        for &edge in &outgoing[out_begin..out] {
                            graph.edges.push(edges[edge as usize]);
                            graph.inputs.push(inputs[edge as usize]);
                        }
                        continue;
                    }
                }
            } else {
                match options.opposite {
                    // Going to and fro along an undirected edge is no way around anything.
                    Opposite::Discard if options.undirected && out_count % 2 == 0 => continue,
                    Opposite::Discard if options.undirected => 1,
                    Opposite::Create => 1,
                    Opposite::Keep if options.merge_duplicates && out_count > 1 => 1,
                    Opposite::Keep => {
                        for &edge in &outgoing[out_begin..out] {
                            graph.edges.push(edges[edge as usize]);
                            graph.inputs.push(inputs[edge as usize]);
                        }
                        continue;
                    }
                    Opposite::Discard if out_count <= in_count => continue,
                    Opposite::KeepIsolated if out_count < in_count => continue,
                    Opposite::Discard | Opposite::KeepIsolated => (out_count - in_count).max(1),
                }
            };
            let inputs = outgoing[out_begin..out]
                .iter()
                .map(|&edge| inputs[edge as usize]);
            let set = sets.union(inputs);
            for _ in 0..count {
                graph.edges.push(edge);
                graph.inputs.push(set);
            }
        }
        graph
    }

    pub(super) fn incoming(&self) -> Vec<u32> {
        sorted_edges(&self.edges, reversed)
    }

    fn out_incidence(&self, vertices: usize) -> Incidence {
        Incidence::new(vertices, self.edges.iter().map(|edge| edge.0))
    }

    fn in_incidence(&self, vertices: usize) -> Incidence {
        Incidence::new(vertices, self.edges.iter().map(|edge| edge.1))
    }

    fn least_inputs(&self, sets: &InputSets) -> Vec<u32> {
        self.inputs.iter().map(|set| sets.least(*set)).collect()
    }

    /// The simple loops that the edges of a directed graph form, each vertex of which has as
    /// many edges going out as coming in. At a vertex that is visited more than once, a loop
    /// turns left as far as possible. Loops come in the order of the first input edges.
    fn loops(&self, vertices: &[Point], sets: &InputSets) -> Vec<Vec<u32>> {
        let mut finder = LoopFinder::new(self, vertices, sets);
        let mut loops = Vec::new();
        for start in 0..self.edges.len() as u32 {
            finder.follow(start, &mut loops);
        }
        sort_by_first_input(&finder.least_inputs, &mut loops);
        loops
    }

    /// The simple loops that the edges of an undirected graph form. Each edge is in one of them,
    /// in the direction in which more of the input goes.
    fn undirected_loops(&self, vertices: &[Point], sets: &InputSets) -> Vec<Vec<u32>> {
        debug_assert!(self.undirected);
        let opposite = self.incoming();
        let mut finder = LoopFinder::new(self, vertices, sets);
        let mut parts: Vec<Vec<Vec<u32>>> = Vec::new();
        for start in 0..self.edges.len() as u32 {
            // The loops of connected edges in the one direction, and in the other.
            let mut directions = [Vec::new(), Vec::new()];
            let mut to_follow = vec![(start, 0)];
            while let Some((edge, direction)) = to_follow.pop() {
                let followed = finder.follow(edge, &mut directions[direction]);
                to_follow.extend(followed.into_iter().filter_map(|edge| {
                    let edge = opposite[edge as usize];
                    finder.is_left(edge).then_some((edge, 1 - direction))
                }));
            }
            for loops in &mut directions {
                sort_by_first_input(&finder.least_inputs, loops);
            }
            let first_input = |loops: &Vec<Vec<u32>>| {
                let first = loops.first().map(|edges| edges[0] as usize);
                first.map_or(NO_INPUT, |edge| finder.least_inputs[edge])
            };
            let [loops, reversed] = directions;
            if !loops.is_empty() {
                parts.push(if first_input(&loops) > first_input(&reversed) {
                    reversed
                } else {
                    loops
                });
            }
        }
        sort_by_key(&mut parts, |loops| {
            finder.least_inputs[loops[0][0] as usize]
        });
        parts.into_iter().flatten().collect()
    }

    /// For each edge, the one that a loop goes on with.
    pub(super) fn left_turns(&self, vertices: &[Point]) -> Vec<Option<u32>> {
        /// An edge at a vertex.
        struct End {
            is_incoming: bool,
            edge: u32,
            other: u32,
            /// The place among the edges to the same vertex.
            rank: usize,
        }
        let mut next = vec![None; self.edges.len()];
        let incoming = self.incoming();
        let out_incidence = self.out_incidence(vertices.len());
        let in_incidence = self.in_incidence(vertices.len());
        for vertex in 0..vertices.len() as u32 {
            let mut ends: Vec<End> = Vec::new();
            let mut out = out_incidence.of(vertex);
            let mut into = in_incidence.of(vertex);
            loop {
                let out_other = (!out.is_empty()).then(|| self.edges[out.start].1);
                let in_other =
                    (!into.is_empty()).then(|| self.edges[incoming[into.start] as usize].0);
                let other = match (out_other, in_other) {
                    (Some(a), Some(b)) => a.min(b),
                    (Some(other), None) | (None, Some(other)) => other,
                    (None, None) => break,
                };
                let out_begin = out.start;
                while !out.is_empty() && self.edges[out.start].1 == other {
                    out.start += 1;
                }
                let in_begin = into.start;
                while !into.is_empty() && self.edges[incoming[into.start] as usize].0 == other {
                    into.start += 1;
                }
                // Edges that go opposite ways take turns, so that they enclose no area.
                let (mut outs, mut ins) = (out_begin..out.start, (in_begin..into.start).rev());
                let excess = ins.len().saturating_sub(outs.len());
                let mut push = |is_incoming, edge| {
                    ends.push(End {
                        is_incoming,
                        edge,
                        other,
                        rank: ends.len(),
                    });
                };
                for at in ins.by_ref().take(excess) {
                    push(true, incoming[at]);
                }
                for at in ins {
                    if let Some(out) = outs.next() {
                        push(false, out as u32);
                    }
                    push(true, incoming[at]);
                }
                for out in outs {
                    push(false, out as u32);
                }
            }
            let Some(first) = ends.first().map(|end| end.other) else {
                continue;
            };
            // Clockwise around the vertex.
            sort_by(&mut ends, |a, b| {
                if a.other == b.other {
                    return a.rank.cmp(&b.rank);
                }
                if a.other == first || b.other == first {
                    return (b.other == first).cmp(&(a.other == first));
                }
                let [a, b, first, center] =
                    [a.other, b.other, first, vertex].map(|at| vertices[at as usize]);
                if ordered_ccw(a, b, first, center) {
                    Ordering::Greater
                } else {
                    Ordering::Less
                }
            });
            let mut arrived: Vec<u32> = Vec::new();
            let mut left: Vec<u32> = Vec::new();
            for end in &ends {
                if end.is_incoming {
                    arrived.push(end.edge);
                } else if let Some(edge) = arrived.pop() {
                    next[edge as usize] = Some(end.edge);
                } else {
                    left.push(end.edge);
                }
            }
            for out in left {
                if let Some(edge) = arrived.pop() {
                    next[edge as usize] = Some(out);
                }
            }
        }
        next
    }

    /// The polygon to whose edges the inside is on the left. `is_full` tells whether no edges at
    /// all mean the whole sphere.
    pub(super) fn polygon(
        &self,
        vertices: &[Point],
        sets: &InputSets,
        is_full: &dyn Fn() -> bool,
    ) -> Polygon {
        if self.edges.is_empty() {
            return if is_full() {
                Polygon::full()
            } else {
                Polygon::default()
            };
        }
        let loops = self.loops(vertices, sets);
        Polygon::from_oriented(self.to_loops(loops, vertices).collect())
    }

    /// The polygon with the places that an odd number of the loops of an undirected graph have on
    /// their smaller sides.
    pub(super) fn nested_polygon(&self, vertices: &[Point], sets: &InputSets) -> Polygon {
        let loops = self.undirected_loops(vertices, sets);
        Polygon::from_nested(
            self.to_loops(loops, vertices)
                .map(Loop::normalized)
                .collect(),
        )
    }

    fn to_loops(&self, loops: Vec<Vec<u32>>, vertices: &[Point]) -> impl Iterator<Item = Loop> {
        loops.into_iter().map(|edges| {
            let from = |edge: u32| vertices[self.edges[edge as usize].0 as usize];
            Loop::new(edges.into_iter().map(from).collect())
        })
    }

    /// The fewest lines that together have each edge of an undirected graph once, by the input
    /// edges they start with.
    pub(super) fn lines(&self, vertices: &[Point], sets: &InputSets) -> Vec<Vec<Point>> {
        debug_assert!(self.undirected);
        let mut walks = Walks {
            graph: self,
            least_inputs: self.least_inputs(sets),
            opposite: self.incoming(),
            out: self.out_incidence(vertices.len()),
            left: self.edges.len() / 2,
            used: vec![false; self.edges.len()],
            ends: vec![0; vertices.len()],
        };
        let mut lines = walks.all();
        sort_by_first_input(&walks.least_inputs, &mut lines);
        let line = |edges: &Vec<u32>| {
            let ends = |&edge: &u32| self.edges[edge as usize];
            let first = edges.first().map(|edge| ends(edge).0);
            first
                .into_iter()
                .chain(edges.iter().map(|edge| ends(edge).1))
                .map(|vertex| vertices[vertex as usize])
                .collect()
        };
        lines.iter().map(line).collect()
    }
}

/// Finds simple loops in a graph.
struct LoopFinder<'a> {
    graph: &'a Graph,
    /// What follows each edge that is in no loop yet.
    next: Vec<Option<u32>>,
    least_inputs: Vec<u32>,
    /// Where each vertex is on the current path.
    position: Vec<Option<usize>>,
}

impl<'a> LoopFinder<'a> {
    fn new(graph: &'a Graph, vertices: &[Point], sets: &InputSets) -> LoopFinder<'a> {
        LoopFinder {
            graph,
            next: graph.left_turns(vertices),
            least_inputs: graph.least_inputs(sets),
            position: vec![None; vertices.len()],
        }
    }

    fn is_left(&self, edge: u32) -> bool {
        self.next[edge as usize].is_some()
    }

    /// Goes from an edge on until it has been everywhere on its way, adds the loops there, and
    /// returns their edges in the order of the way.
    fn follow(&mut self, start: u32, loops: &mut Vec<Vec<u32>>) -> Vec<u32> {
        let mut followed = Vec::new();
        let mut path: Vec<u32> = Vec::new();
        let mut edge = start;
        while let Some(following) = self.next[edge as usize].take() {
            let (from, to) = self.graph.edges[edge as usize];
            self.position[from as usize] = Some(path.len());
            path.push(edge);
            followed.push(edge);
            if let Some(first) = self.position[to as usize] {
                let mut found = path.split_off(first);
                for &edge in &found {
                    let from = self.graph.edges[edge as usize].0;
                    self.position[from as usize] = None;
                }
                start_after_last_input(&self.least_inputs, &mut found);
                loops.push(found);
            }
            edge = following;
        }
        followed
    }
}

/// Rotates a loop so that it starts where the input does: after the last of the input edges, if
/// they follow each other.
fn start_after_last_input(least_inputs: &[u32], edges: &mut [u32]) {
    let input = |at: usize| least_inputs[edges[at] as usize];
    let mut last = 0;
    let mut saw_gap = false;
    for at in 1..edges.len() {
        if input(at) < input(last) {
            saw_gap = true;
        } else if input(at) > input(last) || !saw_gap {
            last = at;
            saw_gap = false;
        }
    }
    let count = edges.len();
    edges.rotate_left((last + 1) % count);
}

fn sort_by_first_input(least_inputs: &[u32], chains: &mut [Vec<u32>]) {
    sort_by_key(chains, |chain| {
        let first = chain[0];
        (least_inputs[first as usize], first)
    });
}

/// Finds lines through all edges of an undirected graph.
struct Walks<'a> {
    graph: &'a Graph,
    least_inputs: Vec<u32>,
    /// For each edge, the one that goes the other way.
    opposite: Vec<u32>,
    out: Incidence,
    /// How many edges are not in a line yet.
    left: usize,
    used: Vec<bool>,
    /// How many lines start at each vertex, minus those that end there.
    ends: Vec<i32>,
}

impl Walks<'_> {
    fn all(&mut self) -> Vec<Vec<u32>> {
        let mut lines: Vec<Vec<u32>> = Vec::new();
        let mut order: Vec<u32> = (0..self.graph.edges.len() as u32).collect();
        sort_by_key(&mut order, |&edge| self.least_inputs[edge as usize]);
        // Lines start and end at the vertices with an odd number of edges.
        for &edge in &order {
            let from = self.graph.edges[edge as usize].0;
            if self.used[edge as usize] || !self.is_odd(from) || self.ends[from as usize] % 2 != 0 {
                continue;
            }
            self.ends[from as usize] += 1;
            let line = self.walk(from);
            if let Some(&last) = line.last() {
                self.ends[self.graph.edges[last as usize].1 as usize] -= 1;
            }
            lines.push(line);
        }
        if self.left > 0 {
            for line in &mut lines {
                self.extend(line);
            }
        }
        // What is left are loops.
        for (at, &edge) in order.iter().enumerate() {
            if self.left == 0 {
                break;
            }
            if self.used[edge as usize] {
                continue;
            }
            let (from, to) = self.graph.edges[edge as usize];
            let input = self.least_inputs[edge as usize];
            let mut excess = 0;
            for &other in &order[at..] {
                if self.least_inputs[other as usize] != input {
                    break;
                }
                if !self.used[other as usize] {
                    let (other_from, other_to) = self.graph.edges[other as usize];
                    excess += i32::from(other_from == from) - i32::from(other_to == from);
                }
            }
            if excess == 1 || to == from {
                let mut line = self.walk(from);
                self.extend(&mut line);
                lines.push(line);
            }
        }
        lines
    }

    fn is_odd(&self, vertex: u32) -> bool {
        self.out.of(vertex).len() % 2 == 1
    }

    /// Follows the edges from a vertex, those of earlier inputs first.
    fn walk(&mut self, mut vertex: u32) -> Vec<u32> {
        let mut line = Vec::new();
        loop {
            let best = self
                .out
                .of(vertex)
                .filter(|&edge| !self.used[edge])
                .min_by_key(|&edge| self.least_inputs[edge]);
            let Some(best) = best else { return line };
            // A line may end here if one is to, and no edge that arrives later was meant to be
            // followed by the best one.
            if (i32::from(self.is_odd(vertex)) - self.ends[vertex as usize]) % 2 == 1 {
                let arrives_before = self.out.of(vertex).any(|edge| {
                    let arriving = self.opposite[edge] as usize;
                    !self.used[arriving] && self.least_inputs[arriving] <= self.least_inputs[best]
                });
                if arrives_before {
                    return line;
                }
            }
            line.push(best as u32);
            self.used[best] = true;
            self.used[self.opposite[best] as usize] = true;
            self.left -= 1;
            vertex = self.graph.edges[best].1;
        }
    }

    /// Adds loops to a line where it passes vertices with edges that are left.
    fn extend(&mut self, line: &mut Vec<u32>) {
        let mut at = 0;
        while at <= line.len() {
            let vertex = match at.checked_sub(1) {
                None => self.graph.edges[line[0] as usize].0,
                Some(before) => self.graph.edges[line[before] as usize].1,
            };
            if self.out.of(vertex).any(|edge| !self.used[edge]) {
                let found = self.walk(vertex);
                line.splice(at..at, found);
            }
            at += 1;
        }
    }
}

/// The graphs of points, lines and polygons that one overlay gives.
pub(super) type Dimensions = [Graph; 3];

/// What is kept of the snapped points, lines and polygon edges until [`reduce`].
pub(super) const BEFORE_REDUCTION: [GraphOptions; 3] = [
    GraphOptions {
        degenerate: Degenerate::Keep,
        ..REDUCED[0]
    },
    GraphOptions {
        degenerate: Degenerate::KeepIsolated,
        ..REDUCED[1]
    },
    GraphOptions {
        degenerate: Degenerate::KeepIsolated,
        opposite: Opposite::KeepIsolated,
        ..REDUCED[2]
    },
];

/// The edges that [`Graph::polygon`] takes.
pub(super) const POLYGON_EDGES: GraphOptions = GraphOptions {
    undirected: false,
    degenerate: Degenerate::Discard,
    merge_duplicates: false,
    opposite: Opposite::Discard,
};

const REDUCED: [GraphOptions; 3] = [
    GraphOptions {
        undirected: false,
        degenerate: Degenerate::Keep,
        merge_duplicates: true,
        opposite: Opposite::Keep,
    },
    GraphOptions {
        undirected: true,
        degenerate: Degenerate::Discard,
        merge_duplicates: true,
        opposite: Opposite::Keep,
    },
    POLYGON_EDGES,
];

/// The edges that [`Graph::nested_polygon`] takes.
pub(super) const UNDIRECTED_POLYGON_EDGES: GraphOptions = GraphOptions {
    undirected: true,
    ..POLYGON_EDGES
};

/// Makes points of lines without length and lines of polygons without area, and removes the
/// points and lines that are on longer lines or on the edges of polygons with an area.
pub(super) fn reduce(
    graphs: Dimensions,
    vertices: &[Point],
    is_full: &dyn Fn() -> bool,
    sets: &mut InputSets,
) -> Dimensions {
    let [points, lines, polygons] = &graphs;
    let degeneracies = polygon_degeneracies(polygons, vertices, is_full);
    let mut is_covered = vec![false; vertices.len()];
    for &(from, to) in lines.edges.iter().chain(&polygons.edges) {
        if from != to {
            is_covered[from as usize] = true;
            is_covered[to as usize] = true;
        }
    }
    let mut reduced: [(Vec<Link>, Vec<InputSet>); 3] = Default::default();
    let mut add = |dimension: usize, graph: &Graph, edge: usize| {
        let (edges, inputs) = &mut reduced[dimension];
        edges.push(graph.edges[edge]);
        inputs.push(graph.inputs[edge]);
    };
    let opposite = polygons.incoming();
    let mut opposite = opposite
        .iter()
        .map(|&edge| reversed(polygons.edges[edge as usize]))
        .peekable();
    let (mut point, mut line, mut side) = (0, 0, 0);
    loop {
        let next = |graph: &Graph, at: usize| graph.edges.get(at).copied().unwrap_or(NO_LINK);
        let (point_edge, line_edge, side_edge) =
            (next(points, point), next(lines, line), next(polygons, side));
        if side_edge <= line_edge && side_edge <= point_edge {
            if side_edge == NO_LINK {
                break;
            }
            match degeneracies[side] {
                Degeneracy::None => {
                    add(2, polygons, side);
                    while next(lines, line) == side_edge {
                        line += 1;
                    }
                }
                Degeneracy::Hole => {}
                Degeneracy::Shell if side_edge.0 != side_edge.1 => {
                    add(1, polygons, side);
                    while next(lines, line) == side_edge {
                        add(1, lines, line);
                        line += 1;
                    }
                }
                Degeneracy::Shell => {
                    if !is_covered[side_edge.0 as usize] {
                        add(0, polygons, side);
                    }
                }
            }
            side += 1;
        } else if line_edge <= point_edge {
            if line_edge.0 != line_edge.1 {
                while opposite.next_if(|&edge| edge < line_edge).is_some() {}
                if opposite.peek() != Some(&line_edge) {
                    add(1, lines, line);
                }
            } else {
                if !is_covered[line_edge.0 as usize] {
                    add(0, lines, line);
                }
                // The one that goes the other way.
                line += 1;
            }
            line += 1;
        } else {
            if !is_covered[point_edge.0 as usize] {
                add(0, points, point);
            }
            point += 1;
        }
    }
    let mut finish = |dimension: usize| {
        let (edges, inputs) = &reduced[dimension];
        Graph::with_all_edges(edges, inputs, REDUCED[dimension], sets)
    };
    [finish(0), finish(1), finish(2)]
}

/// Comes after every edge.
const NO_LINK: Link = (u32::MAX, u32::MAX);

/// Whether an edge of a polygon has no area at its side.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Degeneracy {
    None,
    /// It is outside of the rest of the polygon.
    Shell,
    /// It is inside the polygon.
    Hole,
}

/// Tells which edges of a polygon go to the same vertex or have one that goes the other way.
fn polygon_degeneracies(
    graph: &Graph,
    vertices: &[Point],
    is_full: &dyn Fn() -> bool,
) -> Vec<Degeneracy> {
    let incoming = graph.incoming();
    let mut opposite = incoming
        .iter()
        .map(|&edge| reversed(graph.edges[edge as usize]))
        .peekable();
    let mut is_balanced = vec![true; vertices.len()];
    let is_degenerate: Vec<bool> = graph
        .edges
        .iter()
        .map(|&edge| {
            if edge.0 == edge.1 {
                return true;
            }
            while opposite.next_if(|&other| other < edge).is_some() {}
            let has_opposite = opposite.peek() == Some(&edge);
            if !has_opposite {
                is_balanced[edge.0 as usize] = false;
            }
            has_opposite
        })
        .collect();
    let mut result = vec![Degeneracy::None; graph.edges.len()];
    let degenerate_count = is_degenerate.iter().filter(|&&is| is).count();
    if degenerate_count == 0 {
        return result;
    }
    if degenerate_count == graph.edges.len() {
        result.fill(if is_full() {
            Degeneracy::Hole
        } else {
            Degeneracy::Shell
        });
        return result;
    }
    let finder = DegeneracyFinder {
        graph,
        vertices,
        out: graph.out_incidence(vertices.len()),
        into: graph.in_incidence(vertices.len()),
        incoming: &incoming,
    };
    // A vertex of the edges with an area tells for the others whether they are inside.
    let known = (0..vertices.len() as u32)
        .find(|&vertex| !is_balanced[vertex as usize])
        .map(|vertex| (vertex, finder.contains_sign(vertex) > 0));
    let mut is_visited = vec![false; vertices.len()];
    for start in 0..graph.edges.len() {
        let root = graph.edges[start].0;
        if !is_degenerate[start] || is_visited[root as usize] {
            continue;
        }
        let mut found: Vec<(usize, bool)> = Vec::new();
        let mut root_inside: Option<bool> = None;
        let mut pending = vec![(root, true)];
        is_visited[root as usize] = true;
        while let Some((vertex, same_inside)) = pending.pop() {
            if root_inside.is_none() && !is_balanced[vertex as usize] {
                root_inside = Some((finder.contains_sign(vertex) > 0) == same_inside);
            }
            for edge in finder.out.of(vertex) {
                let to = graph.edges[edge].1;
                let same_along = same_inside != finder.crossing_parity(vertex, to, false);
                if is_degenerate[edge] {
                    found.push((edge, same_along));
                }
                if !is_visited[to as usize] {
                    is_visited[to as usize] = true;
                    pending.push((to, same_along != finder.crossing_parity(to, vertex, true)));
                }
            }
        }
        let root_inside = root_inside.unwrap_or_else(|| {
            known.is_some_and(|(vertex, inside)| {
                let to_root = [vertex, root].map(|at| vertices[at as usize]);
                let mut crosser = Crosser::new(to_root, to_root[0]);
                let sides = graph.edges.iter().zip(&is_degenerate);
                sides.filter(|&(_, &is_degenerate)| !is_degenerate).fold(
                    inside,
                    |inside, (&(from, to), _)| {
                        crosser.move_to(vertices[from as usize]);
                        inside != crosser.edge_or_vertex_crossing(vertices[to as usize])
                    },
                )
            })
        });
        for (edge, same_inside) in found {
            result[edge] = if same_inside == root_inside {
                Degeneracy::Hole
            } else {
                Degeneracy::Shell
            };
        }
    }
    result
}

struct DegeneracyFinder<'a> {
    graph: &'a Graph,
    vertices: &'a [Point],
    out: Incidence,
    into: Incidence,
    incoming: &'a [u32],
}

impl DegeneracyFinder<'_> {
    /// The other ends of the edges at a vertex, with 1 for one that leaves and -1 for one that
    /// arrives.
    fn neighbors(&self, vertex: u32) -> impl Iterator<Item = (u32, i32)> + '_ {
        let out = self
            .out
            .of(vertex)
            .map(|edge| (self.graph.edges[edge].1, 1));
        let into = self.incoming[self.into.of(vertex)]
            .iter()
            .map(|&edge| (self.graph.edges[edge as usize].0, -1));
        out.chain(into)
    }

    /// 1 if the polygon contains a vertex, -1 if it does not.
    fn contains_sign(&self, vertex: u32) -> i32 {
        let mut edges = VertexEdges::new(self.vertices[vertex as usize]);
        for (other, direction) in self.neighbors(vertex) {
            edges.add(self.vertices[other as usize], direction);
        }
        edges.contains_sign()
    }

    /// Whether an odd number of edges is passed when one turns around `vertex` from a fixed
    /// direction to that of `to`; `include_same` counts the edges to `to` as well.
    fn crossing_parity(&self, vertex: u32, to: u32, include_same: bool) -> bool {
        let [center, end] = [vertex, to].map(|at| self.vertices[at as usize]);
        let reference = center.ortho();
        self.neighbors(vertex)
            .filter(|&(other, _)| {
                if other == to {
                    include_same
                } else {
                    ordered_ccw(reference, self.vertices[other as usize], end, center)
                }
            })
            .count()
            % 2
            == 1
    }
}
