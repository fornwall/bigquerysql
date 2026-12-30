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
//! Replaces chains of snapped edges by single edges that pass near all their vertices, without
//! changing on which side of the edges other vertices are.

use std::f64::consts::{FRAC_PI_2, PI};

use super::angles::Angles;
use super::builder::{Snapper, Snapping};
use super::distance::ChordAngle;
use super::graph::{Incidence, InputSet, InputSets, Link, reversed};
use super::limits::{GoesOn, Unfinished};
use super::predicates::{ordered_ccw, sign};
use super::{Edge, Point};
use crate::hash::HashSet;
use crate::stable_sort::sort_by_key;

/// The edges of one dimension and the input edges they come from.
pub(super) type Links = (Vec<Link>, Vec<InputSet>);

/// Snaps edges that do not cross, and leaves out the vertices that a longer edge passes within
/// `radius`, in radians. `dimensions` says for each edge whether it is one of a point, a line or
/// a polygon. The edges of lines come out in both directions.
pub(super) fn simplify(
    edges: &[Edge],
    dimensions: &[usize],
    radius: f64,
    sets: &mut InputSets,
    goes_on: GoesOn<'_>,
) -> Result<(Vec<Point>, [Links; 3]), Unfinished> {
    let snapper = Snapper::snapped(edges, Snapping::within(radius), goes_on)?;
    let mut pieces = Vec::new();
    let mut vertices_of_sites = vec![Vec::new(); snapper.sites.len()];
    for (input, edge) in edges.iter().enumerate() {
        let chain = snapper.chain(input)?;
        let dimension = dimensions[input];
        let mut add = |link| {
            pieces.push(Piece {
                link,
                dimension,
                inputs: InputSet::One(input as u32),
            });
            if dimension == 1 {
                pieces.push(Piece {
                    link: reversed(link),
                    dimension,
                    inputs: InputSet::None,
                });
            }
        };
        for ends in chain.windows(2) {
            add((ends[0], ends[1]));
        }
        match chain[..] {
            [] => {}
            [site] => {
                add((site, site));
                vertices_of_sites[site as usize].push(edge[0]);
            }
            [first, .., last] => {
                vertices_of_sites[first as usize].push(edge[0]);
                vertices_of_sites[last as usize].push(edge[1]);
            }
        }
    }
    sort_by_key(&mut pieces, |piece| (piece.link, piece.dimension));
    let mut simplifier = Simplifier::new(&snapper, &pieces, vertices_of_sites, dimensions, sets);
    simplifier.run();
    let links = simplifier.links;
    Ok((snapper.sites, links))
}

/// An edge from one site to another.
#[derive(Debug, Clone, Copy)]
struct Piece {
    link: Link,
    dimension: usize,
    inputs: InputSet,
}

struct Simplifier<'a> {
    snapper: &'a Snapper<'a>,
    /// In the order of their links, and of those in the order of the dimensions.
    pieces: &'a [Piece],
    outgoing: Incidence,
    /// The pieces in the order of the sites where they end.
    by_end: Vec<u32>,
    incoming: Incidence,
    /// The vertices that have moved to each site.
    vertices_of_sites: Vec<Vec<Point>>,
    dimensions: &'a [usize],
    /// Whether a site has edges to two other ones only, as many to each, so that it can be left
    /// out.
    is_inner: Vec<bool>,
    is_used: Vec<bool>,
    sets: &'a mut InputSets,
    links: [Links; 3],
}

impl<'a> Simplifier<'a> {
    fn new(
        snapper: &'a Snapper<'a>,
        pieces: &'a [Piece],
        vertices_of_sites: Vec<Vec<Point>>,
        dimensions: &'a [usize],
        sets: &'a mut InputSets,
    ) -> Simplifier<'a> {
        let sites = snapper.sites.len();
        let mut by_end: Vec<u32> = (0..pieces.len() as u32).collect();
        sort_by_key(&mut by_end, |&at| reversed(pieces[at as usize].link));
        let ends = by_end.iter().map(|&at| pieces[at as usize].link.1);
        let mut simplifier = Simplifier {
            snapper,
            pieces,
            outgoing: Incidence::new(sites, pieces.iter().map(|piece| piece.link.0)),
            incoming: Incidence::new(sites, ends),
            by_end,
            vertices_of_sites,
            dimensions,
            is_inner: Vec::new(),
            is_used: vec![false; pieces.len()],
            sets,
            links: Default::default(),
        };
        simplifier.is_inner = (0..sites as u32)
            .map(|site| simplifier.can_be_left_out(site))
            .collect();
        simplifier
    }

    fn run(&mut self) {
        // The chains that start at a site that stays, and after them the closed ones.
        for is_closed in [false, true] {
            for at in 0..self.pieces.len() {
                let (from, to) = self.pieces[at].link;
                if self.is_used[at] || (!is_closed && self.is_inner[from as usize]) {
                    continue;
                }
                let has_chain = if is_closed {
                    from != to
                } else {
                    self.is_inner[to as usize]
                };
                if has_chain {
                    self.simplify_chain(from, to);
                } else {
                    self.keep(at);
                }
            }
        }
    }

    fn add(&mut self, piece: Piece) {
        let (links, inputs) = &mut self.links[piece.dimension];
        links.push(piece.link);
        inputs.push(piece.inputs);
    }

    fn keep(&mut self, at: usize) {
        self.is_used[at] = true;
        self.add(self.pieces[at]);
    }

    /// The pieces from one site to another.
    fn pieces_between(&self, from: u32, to: u32) -> std::ops::Range<usize> {
        let range = self.outgoing.of(from);
        let pieces = &self.pieces[range.clone()];
        let first = range.start + pieces.partition_point(|piece| piece.link.1 < to);
        first..range.start + pieces.partition_point(|piece| piece.link.1 <= to)
    }

    fn can_be_left_out(&self, site: u32) -> bool {
        let (outgoing, incoming) = (self.outgoing.of(site), self.incoming.of(site));
        if outgoing.is_empty() || outgoing.len() != incoming.len() {
            return false;
        }
        let outgoing = outgoing.map(|at| (self.pieces[at], self.pieces[at].link.1, 1));
        let incoming = incoming.map(|at| {
            let piece = self.pieces[self.by_end[at] as usize];
            (piece, piece.link.0, -1)
        });
        let ends: Vec<(Piece, u32, i32)> = outgoing.chain(incoming).collect();
        let mut others: [Option<u32>; 2] = [None; 2];
        (0..self.links.len()).all(|dimension| {
            let (mut balance, mut to_itself, mut to_others) = (0, 0, [0; 2]);
            for &(_, other, direction) in ends
                .iter()
                .filter(|(piece, ..)| piece.dimension == dimension)
            {
                balance += direction;
                if other == site {
                    to_itself += 1;
                } else if *others[0].get_or_insert(other) == other {
                    to_others[0] += 1;
                } else if *others[1].get_or_insert(other) == other {
                    to_others[1] += 1;
                } else {
                    return false;
                }
            }
            balance == 0 && to_others[0] == to_others[1] && (to_itself == 0 || to_others[0] > 0)
        })
    }

    /// Follows a chain up to a site that stays or back to its start, and makes edges of parts of
    /// it that are as long as possible.
    fn simplify_chain(&mut self, mut from: u32, mut to: u32) {
        let start = from;
        let mut is_done = false;
        while !is_done {
            let mut chain = vec![from];
            let mut avoided = HashSet::default();
            avoided.insert(from);
            let mut directions = Directions::new(self.snapper.sites[from as usize]);
            let is_short = self.avoid_sites([from, from, to], &mut avoided, &mut directions);
            loop {
                chain.push(to);
                avoided.insert(to);
                is_done = !self.is_inner[to as usize] || to == start;
                if is_done {
                    break;
                }
                let after = self.outgoing.of(to).map(|at| self.pieces[at].link.1);
                let Some(next) = { after }.find(|&next| next != from && next != to) else {
                    debug_assert!(false, "an inner site has two others next to it");
                    return;
                };
                (from, to) = (to, next);
                if !is_short
                    || !self.pass_vertices_of(from, &mut directions)
                    || !self.avoid_sites([chain[0], from, to], &mut avoided, &mut directions)
                    || !directions.can_reach(self.snapper.sites[to as usize])
                {
                    break;
                }
            }
            if let [from, to] = chain[..] {
                for (from, to) in [(from, to), (to, from)] {
                    for at in self.pieces_between(from, to) {
                        self.keep(at);
                    }
                }
            } else {
                self.merge(&chain);
            }
        }
    }

    /// Has the edge pass near the vertices that have moved to a site.
    fn pass_vertices_of(&self, site: u32, directions: &mut Directions) -> bool {
        let mut vertices = self.vertices_of_sites[site as usize].iter();
        vertices.all(|&vertex| directions.pass_near(vertex, self.snapper.snap_radius))
    }

    /// Has the edge that starts at `start`, and now gets longer from `from` to `to`, keep its
    /// distance from the sites on the way.
    fn avoid_sites(
        &self,
        [start, from, to]: [u32; 3],
        avoided: &mut HashSet<u32>,
        directions: &mut Directions,
    ) -> bool {
        let sites = &self.snapper.sites;
        let [p0, p1, p2] = [start, from, to].map(|site| sites[site as usize]);
        let length = ChordAngle::between(p0, p2);
        if length < ChordAngle::between(p0, p1) || length >= self.snapper.min_length_to_split {
            return false;
        }
        let pieces = self.pieces_between(from, to);
        let inputs = pieces
            .chain(self.pieces_between(to, from))
            .flat_map(|at| self.sets.members(&self.pieces[at].inputs));
        let near = inputs
            .map(|&input| &self.snapper.edge_sites[input as usize])
            .min_by_key(|near| near.len());
        near.into_iter().flatten().all(|&site| {
            let p = sites[site as usize];
            if ChordAngle::between(p0, p) >= length || !avoided.insert(site) {
                return true;
            }
            let is_left = if from == start {
                sign(p1, p2, p) > 0
            } else {
                ordered_ccw(p0, p2, p, p1)
            };
            directions.avoid(p, self.snapper.min_edge_separation, is_left)
        })
    }

    /// Makes one edge of every line of edges that follow a chain, in either direction.
    fn merge(&mut self, chain: &[u32]) {
        let between = |this: &Self, from, to| {
            let there = this.pieces_between(from, to);
            there.chain(this.pieces_between(to, from))
        };
        let mut merged: Vec<Vec<u32>> = vec![Vec::new(); between(self, chain[0], chain[1]).count()];
        let mut of_points = Vec::new();
        for (step, ends) in chain.windows(2).enumerate() {
            if step > 0 {
                for at in self.pieces_between(ends[0], ends[0]) {
                    of_points.extend_from_slice(self.sets.members(&self.pieces[at].inputs));
                    self.is_used[at] = true;
                }
            }
            for (at, inputs) in between(self, ends[0], ends[1]).zip(&mut merged) {
                inputs.extend_from_slice(self.sets.members(&self.pieces[at].inputs));
                self.is_used[at] = true;
            }
        }
        self.assign(of_points, &mut merged);
        let (first, last) = (chain[0], chain[chain.len() - 1]);
        for (at, inputs) in between(self, first, chain[1]).zip(merged) {
            let Piece {
                link, dimension, ..
            } = self.pieces[at];
            let inputs = self.sets.union(inputs.into_iter().map(InputSet::One));
            self.add(Piece {
                link: if link.0 == first {
                    (first, last)
                } else {
                    (last, first)
                },
                dimension,
                inputs,
            });
        }
    }

    /// Gives input edges that have shrunk to a point to the merged edge with the numbers around
    /// theirs.
    fn assign(&self, mut of_points: Vec<u32>, merged: &mut [Vec<u32>]) {
        if of_points.is_empty() {
            return;
        }
        of_points.sort_unstable();
        let mut starts: Vec<(u32, usize)> = merged
            .iter()
            .enumerate()
            .filter_map(|(at, inputs)| Some((*inputs.iter().min()?, at)))
            .collect();
        starts.sort_unstable();
        let dimension = |input: u32| self.dimensions[input as usize];
        for input in of_points {
            let after = starts.partition_point(|&(first, _)| first <= input);
            let before = after.checked_sub(1).map(|at| starts[at]);
            let before = before.filter(|&(first, _)| dimension(first) == dimension(input));
            if let Some((_, at)) = before.or_else(|| starts.get(after).copied()) {
                merged[at].push(input);
            }
        }
    }
}

/// The directions from a point in which an edge can go.
struct Directions {
    from: Point,
    /// Two vectors at right angles to each other and to `from`.
    axes: [Point; 2],
    allowed: Angles,
    /// What to avoid, held back until `allowed` is at most half a turn, and whether each is on
    /// the left.
    held_back: Vec<(Angles, bool)>,
}

impl Directions {
    fn new(from: Point) -> Directions {
        let [x, y, z] = from.0.map(f64::abs);
        let least = if x < y {
            if x < z { 0 } else { 2 }
        } else if y < z {
            1
        } else {
            2
        };
        let [next, last] = [(least + 1) % 3, (least + 2) % 3];
        let p = from.0;
        let mut axes = [Point([0.0; 3]); 2];
        axes[1].0[next] = p[last];
        axes[1].0[last] = -p[next];
        axes[0].0[least] = p[next] * p[next] + p[last] * p[last];
        axes[0].0[next] = -p[next] * p[least];
        axes[0].0[last] = -p[last] * p[least];
        Directions {
            from,
            axes,
            allowed: Angles::ALL,
            held_back: Vec::new(),
        }
    }

    fn direction(&self, to: Point) -> f64 {
        to.dot(self.axes[1]).atan2(to.dot(self.axes[0]))
    }

    /// Half the angle that a circle fills as seen from the start, rounded up or down; π if the
    /// start is in it.
    fn half_width(&self, center: Point, radius: ChordAngle, rounds_up: bool) -> f64 {
        const ERROR: f64 = 0.5 * f64::EPSILON;
        let direction = if rounds_up { 1.0 } else { -1.0 };
        let radius2 = radius.length2();
        let distance2 =
            ChordAngle::between(self.from, center).length2() - 64.0 * ERROR * ERROR * direction;
        if distance2 <= radius2 {
            return PI;
        }
        let sin2 = |length2: f64| length2 * (1.0 - 0.25 * length2);
        let half = (sin2(radius2) / sin2(distance2)).sqrt().asin();
        half + direction * ((2.0 * 10.0 + 4.0) * ERROR + 17.0 * ERROR * half)
    }

    fn can_reach(&self, end: Point) -> bool {
        let direction = self.direction(end);
        ChordAngle::between(self.from, end) <= ChordAngle::RIGHT
            && self.allowed.has(direction)
            && !{ &self.held_back }
                .iter()
                .any(|(avoided, _)| avoided.has(direction))
    }

    fn pass_near(&mut self, center: Point, radius: ChordAngle) -> bool {
        let half = self.half_width(center, radius, false);
        if half >= PI {
            return true;
        }
        if half < 0.0 {
            self.allowed = Angles::NONE;
            return false;
        }
        let near = Angles::around(self.direction(center), half, half);
        self.allowed = self.allowed.intersection(near);
        for (avoided, is_left) in std::mem::take(&mut self.held_back) {
            self.remove(avoided, is_left);
        }
        !self.allowed.is_none()
    }

    /// Keeps a circle on the left or the right of the edge.
    fn avoid(&mut self, center: Point, radius: ChordAngle, is_left: bool) -> bool {
        let half = self.half_width(center, radius, true);
        if half >= PI {
            self.allowed = Angles::NONE;
            return false;
        }
        let direction = self.direction(center);
        let [right, left] = if is_left {
            [half, FRAC_PI_2]
        } else {
            [FRAC_PI_2, half]
        };
        let avoided = Angles::around(direction, right, left);
        if self.allowed.is_all() {
            self.held_back.push((avoided, is_left));
            return true;
        }
        self.remove(avoided, is_left);
        !self.allowed.is_none()
    }

    fn remove(&mut self, avoided: Angles, is_left: bool) {
        self.allowed = if !self.allowed.has_all_of(avoided) {
            self.allowed.intersection(avoided.complement())
        } else if is_left {
            Angles::new(self.allowed.start, avoided.start)
        } else {
            Angles::new(avoided.end, self.allowed.end)
        };
    }
}
