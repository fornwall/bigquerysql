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
//! Snaps edges together: moves vertices that are near each other to one place, and edges that
//! pass near a vertex over that vertex, without changing which of the edges cross.

use std::f64::consts::FRAC_1_SQRT_2;

use super::cell::CellId;
use super::crossing::{INTERSECTION_ERROR, intersection, robust_cross};
use super::distance::{
    ChordAngle, distance_to_edge, distance_with_cross, is_edge_near, project, project_with_cross,
};
use super::limits::{GoesOn, MOST_CROSSINGS, Unfinished, count};
use super::predicates::{
    Excluded, compare_distance, compare_distances, compare_edge_directions, compare_edge_distance,
    edge_circumcenter_sign, sign, voronoi_site_exclusion,
};
use super::tree::{Bounds, Crossings, Tree};
use super::{Edge, Point, compare};
use crate::hash::HashMap;
use crate::stable_sort::sort_by;

/// Where vertices may be and how near to each other.
#[derive(Debug, Clone, Copy)]
pub struct Snapping {
    /// How far vertices move at most, in radians.
    radius: f64,
    /// The least distance between two vertices of the result.
    vertex_separation: f64,
    /// The least distance between an edge of the result and a vertex that is not on it.
    edge_separation: f64,
    /// The number of steps of a grid for each degree, if vertices have to be on one.
    steps_per_degree: Option<f64>,
    /// Whether edges stay as they are if they and the vertices already keep these distances, and
    /// not only the radius.
    keeps_snapped: bool,
}

impl Snapping {
    /// The most decimal places that [`Snapping::to_decimals`] takes.
    pub const MAX_DECIMALS: u32 = 10;

    /// Vertices nearer to each other than a distance in radians become one. The others stay
    /// where they are.
    pub fn within(radius: f64) -> Snapping {
        Snapping {
            radius,
            vertex_separation: radius,
            edge_separation: 0.5 * radius,
            steps_per_degree: None,
            keeps_snapped: true,
        }
    }

    /// Vertices move to the nearest place whose longitude and latitude in degrees have a number of
    /// decimal places.
    pub fn to_decimals(decimals: u32) -> Snapping {
        let steps = (0..decimals.min(Self::MAX_DECIMALS)).fold(1.0, |steps, _| steps * 10.0);
        let step = degrees(1.0 / steps);
        let radius =
            degrees(FRAC_1_SQRT_2 / steps) + (9.0 * std::f64::consts::SQRT_2 + 1.5) * f64::EPSILON;
        // The bounds that S2 has found for the nearest places of such a grid.
        let vertex_separation =
            (0.471 * radius).max(radius - degrees(FRAC_1_SQRT_2 * (1.0 / steps)));
        let edge_separation = (0.277 * step)
            .max(0.222 * radius)
            .max(0.5 * (vertex_separation / radius) * vertex_separation);
        Snapping {
            radius,
            vertex_separation,
            edge_separation,
            steps_per_degree: Some(steps),
            keeps_snapped: true,
        }
    }

    /// If `also_snapped`, edges pass over each vertex within the radius even where an earlier
    /// snapping could have left them and nothing else has to move.
    #[must_use]
    pub fn with_edges(self, also_snapped: bool) -> Snapping {
        Snapping {
            keeps_snapped: !also_snapped,
            ..self
        }
    }

    /// Where a vertex goes that has no other one near it.
    fn place(&self, vertex: Point) -> Point {
        let Some(steps) = self.steps_per_degree else {
            return vertex;
        };
        let on_grid = |degrees: f64| (degrees * steps).round_ties_even() * (1.0 / steps);
        Point::from_degrees(on_grid(vertex.longitude()), on_grid(vertex.latitude()))
    }
}

fn degrees(degrees: f64) -> f64 {
    (std::f64::consts::PI / 180.0) * degrees
}

/// What became of edges.
#[derive(Debug, Default)]
pub(super) struct Snapped {
    pub(super) vertices: Vec<Point>,
    /// The vertices that each edge now passes; only one if the edge has shrunk to a point.
    pub(super) chains: Vec<Vec<u32>>,
}

/// Snaps edges to each other and to `crossings`, the points where some of them cross. Edges that
/// cross get a vertex where they do.
pub(super) fn snap(
    edges: &[Edge],
    crossings: &[Point],
    snapping: Snapping,
    goes_on: GoesOn<'_>,
) -> Result<Snapped, Unfinished> {
    let mut snapper = Snapper::new(edges, snapping, goes_on);
    let mut vertices: Vec<Point> = edges.iter().flatten().chain(crossings).copied().collect();
    let edge_at = |at: usize| edges[at];
    let crossed = Crossings::new(edges.len(), &edge_at);
    for (at, &edge) in edges.iter().enumerate() {
        let steps = crossed.after(at, &mut |other, is_crossing| {
            if is_crossing {
                vertices.push(intersection(edge, edges[other]));
            }
        });
        count(goes_on, 32 * steps)?;
        if vertices.len() - 2 * edges.len() > MOST_CROSSINGS {
            return Err(Unfinished::Exhausted);
        }
    }
    let has_crossings = vertices.len() > 2 * edges.len();
    let have_moved = snapper.choose_sites(&vertices)?;
    snapper.collect_edge_sites()?;
    // Edges that keep half the radius from every vertex can be what an earlier snapping gave.
    let has_to_move =
        !snapping.keeps_snapped || has_crossings || have_moved || snapper.has_edges_near_sites();
    let chains = if has_to_move {
        snapper.add_extra_sites()?;
        let chains = (0..edges.len()).map(|edge| snapper.chain(edge));
        chains.collect::<Result<_, _>>()?
    } else {
        (0..edges.len()).map(|edge| snapper.ends(edge)).collect()
    };
    Ok(Snapped {
        vertices: snapper.sites,
        chains,
    })
}

/// The places that vertices move to are called sites. Each edge passes the sites whose Voronoi
/// regions it goes through, as far as they are within the snap radius.
pub(super) struct Snapper<'a> {
    snapping: Snapping,
    goes_on: GoesOn<'a>,
    edges: &'a [Edge],
    edge_tree: Tree,
    pub(super) sites: Vec<Point>,
    /// The sites near each edge by their distance from its start.
    pub(super) edge_sites: Vec<Vec<u32>>,
    min_site_separation: ChordAngle,
    /// How near an edge can pass to a site that is not one of its vertices.
    pub(super) min_edge_separation: ChordAngle,
    pub(super) snap_radius: ChordAngle,
    snap_radius_sin2: f64,
    /// How far from a site an edge can be and still be affected by it.
    query_radius: f64,
    query_limit: ChordAngle,
    max_adjacent_separation: ChordAngle,
    /// How far a snapped edge can be from the original one.
    max_deviation: f64,
    /// Edges that are shorter have no point too far from the original one.
    pub(super) min_length_to_split: ChordAngle,
    check_all_crossings: bool,
}

fn rounded_up(radians: f64) -> ChordAngle {
    let angle = ChordAngle::from_radians(radians);
    angle.plus_error(angle.radians_error())
}

impl<'a> Snapper<'a> {
    fn new(edges: &'a [Edge], snapping: Snapping, goes_on: GoesOn<'a>) -> Snapper<'a> {
        // A vertex can be as far from an edge as rounding puts the crossing of two edges.
        let radius = snapping.radius + INTERSECTION_ERROR;
        let max_deviation = 1.1 * radius;
        let min_edge_separation = snapping.edge_separation;
        let d = radius.sin();
        let max_adjacent_separation = rounded_up(2.0 * radius);
        let query_radius = max_deviation + min_edge_separation;
        let query_limit = ChordAngle::from_radians(query_radius);
        Snapper {
            snapping,
            goes_on,
            edges,
            edge_tree: Tree::new(edges.iter().copied()),
            sites: Vec::new(),
            edge_sites: Vec::new(),
            min_site_separation: ChordAngle::from_radians(snapping.vertex_separation),
            min_edge_separation: ChordAngle::from_radians(min_edge_separation),
            snap_radius: rounded_up(radius),
            snap_radius_sin2: d * d
                + ((9.5 * d + 2.5 + 2.0 * 3f64.sqrt()) * d + 9.0 * f64::EPSILON) * f64::EPSILON,
            query_radius,
            query_limit: query_limit.plus_error(query_limit.edge_error()),
            max_adjacent_separation: max_adjacent_separation
                .plus_error(max_adjacent_separation.point_error()),
            max_deviation,
            min_length_to_split: ChordAngle::from_radians(
                2.0 * (radius.sin() / max_deviation.sin()).acos(),
            ),
            check_all_crossings: max_deviation > radius + min_edge_separation,
        }
    }

    /// Chooses the sites for edges that do not cross.
    pub(super) fn snapped(
        edges: &'a [Edge],
        snapping: Snapping,
        goes_on: GoesOn<'a>,
    ) -> Result<Snapper<'a>, Unfinished> {
        let mut snapper = Snapper::new(edges, snapping, goes_on);
        snapper.choose_sites(edges.as_flattened())?;
        snapper.collect_edge_sites()?;
        snapper.add_extra_sites()?;
        Ok(snapper)
    }

    /// Makes sites of the places of vertices, except where they are too near to another site, and
    /// says whether a vertex has to move.
    fn choose_sites(&mut self, vertices: &[Point]) -> Result<bool, Unfinished> {
        let mut sorted: Vec<(CellId, Point)> = vertices
            .iter()
            .map(|&vertex| (CellId::of_point(vertex), vertex))
            .collect();
        sort_by(&mut sorted, |a, b| {
            a.0.cmp(&b.0).then_with(|| compare(&a.1, &b.1))
        });
        sorted.dedup();
        // The sites in the cells of a grid that are larger than the least distance between sites.
        let separation = self.min_site_separation.length2().sqrt() * (1.0 + 1e-9) + 1e-300;
        let cell = |coordinate: f64| (coordinate / (4.0 * separation)).floor() as i64;
        let mut grid: HashMap<[i64; 3], Vec<u32>> = HashMap::default();
        let mut have_moved = false;
        for (_, vertex) in sorted {
            count(self.goes_on, 64)?;
            let place = self.snapping.place(vertex);
            have_moved |= place != vertex;
            let vertex = place;
            let low = vertex.0.map(|coordinate| cell(coordinate - separation));
            let high = vertex.0.map(|coordinate| cell(coordinate + separation));
            let is_near = (low[0]..=high[0]).any(|x| {
                (low[1]..=high[1]).any(|y| {
                    (low[2]..=high[2]).any(|z| {
                        grid.get(&[x, y, z]).is_some_and(|sites| {
                            sites.iter().any(|&site| {
                                let site = self.sites[site as usize];
                                compare_distance(vertex, site, self.min_site_separation) <= 0
                            })
                        })
                    })
                })
            });
            if is_near {
                have_moved = true;
            } else {
                grid.get_or_insert_with(vertex.0.map(cell), Vec::new)
                    .push(self.sites.len() as u32);
                self.sites.push(vertex);
            }
        }
        Ok(have_moved)
    }

    /// Whether an edge is nearer to a site than the snapping of edges leaves it.
    fn has_edges_near_sites(&self) -> bool {
        self.edges.iter().zip(&self.edge_sites).any(|(edge, near)| {
            near.iter().any(|&site| {
                let site = self.sites[site as usize];
                !edge.contains(&site)
                    && compare_edge_distance(site, *edge, self.min_edge_separation) < 0
            })
        })
    }

    /// The sites at the ends of an edge.
    fn ends(&self, edge: usize) -> Vec<u32> {
        let near = &self.edge_sites[edge];
        let site_at = |end: &Point| {
            let mut sites = near.iter().copied();
            sites.find(|&site| self.sites[site as usize] == *end)
        };
        let mut ends: Vec<u32> = self.edges[edge].iter().filter_map(site_at).collect();
        ends.dedup();
        ends
    }

    /// Finds the sites near each edge.
    fn collect_edge_sites(&mut self) -> Result<(), Unfinished> {
        let tree = Tree::new(self.sites.iter().map(|&site| [site, site]));
        self.edge_sites = Vec::with_capacity(self.edges.len());
        for &edge in self.edges {
            let mut near = Vec::new();
            let cross = robust_cross(edge[0], edge[1]);
            tree.visit_along(edge, self.query_radius, &mut |site| {
                if distance_with_cross(self.sites[site], edge, || cross) <= self.query_limit {
                    near.push(site as u32);
                }
            });
            count(self.goes_on, 64 * (1 + near.len()))?;
            sort_by(&mut near, |&a, &b| {
                self.compare_sites(edge[0], a, b).cmp(&0)
            });
            self.edge_sites.push(near);
        }
        Ok(())
    }

    /// Compares the distances of two sites from `x`.
    fn compare_sites(&self, x: Point, a: u32, b: u32) -> i32 {
        compare_distances(x, self.sites[a as usize], self.sites[b as usize])
    }

    /// Adds sites where a snapped edge would otherwise be too far from the original one or too
    /// near to a site that it does not pass, until no more are needed.
    fn add_extra_sites(&mut self) -> Result<(), Unfinished> {
        let mut changed = vec![true; self.edges.len()];
        loop {
            let edges: Vec<usize> = (0..self.edges.len()).filter(|&at| changed[at]).collect();
            if edges.is_empty() {
                return Ok(());
            }
            // In the first round, edges that a new site is near to are looked at again anyway.
            changed.fill(false);
            for edge in edges {
                let chain = self.chain(edge)?;
                changed[edge] = false;
                self.add_extra_sites_of_edge(edge, &chain, &mut changed);
            }
        }
    }

    fn add_extra_sites_of_edge(&mut self, edge: usize, chain: &[u32], changed: &mut [bool]) {
        let [a0, a1] = self.edges[edge];
        if chain.is_empty() {
            return;
        }
        let near = self.edge_sites[edge].clone();
        let mut next = 0;
        let mut at = 0;
        while at < near.len() {
            let site = near[at];
            if site == chain[next] {
                next += 1;
                if next == chain.len() {
                    return;
                }
            } else if next == 0 {
                at += 1;
                continue;
            }
            let [v0, v1] = [chain[next - 1], chain[next]].map(|site| self.sites[site as usize]);
            if site == chain[next - 1] {
                if ChordAngle::between(v0, v1) >= self.min_length_to_split
                    && !is_edge_near([a0, a1], [v0, v1], self.max_deviation)
                {
                    let middle = (project(v0, [a0, a1]) + project(v1, [a0, a1])).normalize();
                    self.add_extra_site(self.separation_site(middle, [v0, v1], edge), changed);
                    return;
                }
                at += 1;
                continue;
            }
            let avoided = self.sites[site as usize];
            let is_too_near = || {
                self.min_edge_separation > ChordAngle::ZERO
                    && compare_edge_distance(avoided, [v0, v1], self.min_edge_separation) < 0
            };
            let changes_sides = || {
                self.check_all_crossings
                    && sign(a0, a1, avoided) != sign(v0, v1, avoided)
                    && [[a0, avoided], [avoided, a1], [v0, avoided], [avoided, v1]]
                        .into_iter()
                        .all(|direction| compare_edge_directions([a0, a1], direction) > 0)
            };
            if is_too_near() || changes_sides() {
                self.add_extra_site(self.separation_site(avoided, [v0, v1], edge), changed);
                // Go on with the next vertex of the chain.
                while at + 1 < near.len() && near[at + 1] != chain[next] {
                    at += 1;
                }
            }
            at += 1;
        }
    }

    fn add_extra_site(&mut self, site: Point, changed: &mut [bool]) {
        let number = self.sites.len() as u32;
        self.sites.push(site);
        let mut near = Vec::new();
        let bounds = Bounds::of_edge([site, site]).expanded(self.query_radius);
        self.edge_tree.visit(&bounds, &mut |edge| {
            if distance_to_edge(site, self.edges[edge]) <= self.query_limit {
                near.push(edge);
            }
        });
        for edge in near {
            let from = self.edges[edge][0];
            let position = self.edge_sites[edge]
                .partition_point(|&other| self.compare_sites(from, other, number) < 0);
            self.edge_sites[edge].insert(position, number);
            changed[edge] = true;
        }
    }

    /// A point of an edge near `avoided` that belongs to neither of the sites `v0` and `v1`.
    fn separation_site(&self, avoided: Point, [v0, v1]: [Point; 2], edge: usize) -> Point {
        let [x, y] = self.edges[edge];
        let direction = y - x;
        let normal = robust_cross(x, y);
        let site = project_with_cross(avoided, [x, y], normal);
        let first = self.coverage_end(v0, normal);
        let last = self.coverage_end(v1, -normal);
        self.snapping.place(if (site - first).dot(direction) < 0.0 {
            first
        } else if (last - site).dot(direction) < 0.0 {
            last
        } else {
            site
        })
    }

    /// Where a line with the direction `normal` leaves the circle with the snap radius around a
    /// site.
    fn coverage_end(&self, site: Point, normal: Point) -> Point {
        let n2 = normal.norm2();
        let distance = normal.dot(site);
        let along = normal.cross(site);
        let across = site * n2 - normal * distance;
        let middle = across * (1.0 - self.snap_radius_sin2).sqrt();
        let half = (self.snap_radius_sin2 * n2 - distance * distance).max(0.0);
        (middle + along * half.sqrt()).normalize()
    }

    /// The sites that an edge passes.
    pub(super) fn chain(&self, edge: usize) -> Result<Vec<u32>, Unfinished> {
        let [x, y] = self.edges[edge];
        let site_at = |site: u32| self.sites[site as usize];
        let mut chain: Vec<u32> = Vec::new();
        count(self.goes_on, 32 * (1 + self.edge_sites[edge].len()))?;
        for &site in &self.edge_sites[edge] {
            let c = site_at(site);
            if compare_edge_distance(c, [x, y], self.snap_radius) > 0 {
                continue;
            }
            let mut is_passed = true;
            while let Some(&last) = chain.last() {
                let b = site_at(last);
                if ChordAngle::between(b, c) >= self.max_adjacent_separation {
                    break;
                }
                match voronoi_site_exclusion(b, c, [x, y], self.snap_radius) {
                    Excluded::First => {
                        chain.pop();
                        continue;
                    }
                    Excluded::Second => {
                        is_passed = false;
                        break;
                    }
                    Excluded::Neither => {}
                }
                let Some(&before) = chain.iter().rev().nth(1) else {
                    break;
                };
                let a = site_at(before);
                if ChordAngle::between(a, c) >= self.max_adjacent_separation {
                    break;
                }
                // The site in the middle is not passed if its region ends before the edge.
                let side = sign(x, y, b);
                if sign(a, b, c) == side || edge_circumcenter_sign([x, y], [a, b, c]) != side {
                    break;
                }
                chain.pop();
            }
            if is_passed {
                chain.push(site);
            }
        }
        Ok(chain)
    }
}
