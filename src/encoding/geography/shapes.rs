//! Makes geographies of coordinates: the checks that BigQuery does on each shape, and the union
//! that puts the shapes in normal form.

use std::collections::BTreeMap;

use super::sphere::limits::{GoesOn, Unfinished};
use super::sphere::overlay::{
    Boundaries, LineModel, Operation, Overlay, PolygonModel, Region, Snapping, enclosed, overlay,
    snap_edges,
};
use super::sphere::polygon::{
    INSIDE_ON_THE_RIGHT, Loop, Polygon, crossing_error, orientation_error,
};
use super::sphere::{EARTH_RADIUS, Edge, Point};
use super::{Error, Geography, degrees_text, planar};
use crate::encoding::double::format_g;

/// Vertices nearer to each other than this become one: a micrometer on the earth, in radians.
pub const SNAP_RADIUS: f64 = 1e-6 / EARTH_RADIUS;

/// Edges at least as long as this get a vertex in the middle.
const MAX_EDGE: f64 = 0.75 * std::f64::consts::PI;

/// A longitude and a latitude in degrees.
pub(super) type Degrees = [f64; 2];

/// How to read the edges of lines and polygons.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Options {
    /// Whether the inside of a polygon is to the left of its rings, instead of on the smaller side
    /// of the first one.
    pub oriented: bool,
    /// Whether edges are straight on a map of longitudes and latitudes, instead of the shortest on
    /// the sphere.
    pub planar: bool,
    /// Whether rings that no polygon can have, as they cross for example, stand for the places
    /// that they go around an odd number of times.
    pub make_valid: bool,
}

impl Options {
    /// The way in which values are read that are not arguments of a function: parameters and
    /// what is loaded.
    pub const VALUE: Options = Options {
        oriented: true,
        planar: false,
        make_valid: false,
    };
}

/// Shapes as an input format has them.
#[derive(Debug, Default)]
pub(super) struct Shapes {
    pub(super) points: Vec<Degrees>,
    /// Each with its place in the input, which errors name.
    pub(super) lines: Vec<(usize, Vec<Degrees>)>,
    /// The rings of each, closed, and its place in the input.
    pub(super) polygons: Vec<(usize, Vec<Vec<Degrees>>)>,
    /// Whether the whole sphere is among the shapes.
    pub(super) is_full: bool,
    /// Whether places are positions in the text; otherwise they number the shapes.
    pub(super) has_positions: bool,
}

/// The rings of a polygon, and whether each of them goes clockwise on the map, if that matters.
struct Rings {
    rings: Vec<Vec<Point>>,
    clockwise: Option<Vec<bool>>,
}

impl Shapes {
    /// Adds a line, with its number as its place.
    pub(super) fn add_line(&mut self, vertices: Vec<Degrees>) {
        self.lines.push((self.lines.len() + 1, vertices));
    }

    /// Adds a polygon, with its number as its place.
    pub(super) fn add_polygon(&mut self, rings: Vec<Vec<Degrees>>) {
        self.polygons.push((self.polygons.len() + 1, rings));
    }

    /// The union of the shapes.
    pub(super) fn union(self, options: Options) -> Result<Geography, Error> {
        let Options {
            oriented,
            planar,
            make_valid,
        } = options;
        if make_valid && oriented {
            return Err(Error(
                "Options make_valid and oriented are not compatible.".to_owned(),
            ));
        }
        if planar && oriented {
            return Err(Error(
                "Options planar and oriented are not compatible.".to_owned(),
            ));
        }
        let several_points = self.points.len() > 1;
        let position = if self.has_positions {
            "at position "
        } else {
            ""
        };
        let in_shape = |name: &'static str, shapes: usize| {
            move |place: usize| {
                move |error: Error| error.at(shapes > 1, format_args!("{name} {position}{place}"))
            }
        };
        let in_line = in_shape("linestring", self.lines.len());
        let in_polygon = in_shape("polygon", self.polygons.len());
        // All coordinates are converted before any shape is checked.
        let to_point = |(at, degrees): (usize, Degrees)| {
            point(degrees, "")
                .map_err(|error| error.at(several_points, format_args!("point {}", at + 1)))
        };
        let points = self.points.into_iter().enumerate().map(to_point);
        let points: Vec<Point> = points.collect::<Result<_, Error>>()?;
        let lines = self.lines.into_iter().map(|(place, vertices)| {
            let vertices = to_points(&vertices, planar).map_err(in_line(place))?;
            Ok((place, vertices))
        });
        let lines: Vec<(usize, Vec<Point>)> = lines.collect::<Result<_, Error>>()?;
        let polygons = self.polygons.into_iter().map(|(place, mut rings)| {
            if make_valid {
                rings.iter_mut().for_each(close);
            }
            let clockwise = planar.then(|| {
                let rings = rings.iter().filter(|ring| !ring.is_empty());
                rings.map(|ring| is_clockwise(ring)).collect()
            });
            let rings = rings.iter().map(|ring| to_points(ring, planar));
            let rings = rings.collect::<Result<_, _>>().map_err(in_polygon(place))?;
            Ok((place, Rings { rings, clockwise }))
        });
        let polygons: Vec<(usize, Rings)> = polygons.collect::<Result<_, Error>>()?;
        let lines = lines
            .into_iter()
            .map(|(place, vertices)| line(vertices).map_err(in_line(place)));
        let lines: Vec<Vec<Point>> = lines.collect::<Result<_, Error>>()?;
        let polygons = polygons
            .into_iter()
            .map(|(place, Rings { rings, clockwise })| {
                let inside = match &clockwise {
                    Some(clockwise) => Inside::OnMap { clockwise },
                    None if oriented => Inside::Left,
                    None => Inside::Smaller,
                };
                let to_repair = make_valid.then(|| rings.clone());
                polygon_with(rings, inside)
                    .or_else(|error| to_repair.as_deref().and_then(repaired).ok_or(error))
                    .map_err(in_polygon(place))
            });
        let polygons: Vec<Polygon> = polygons.collect::<Result<_, Error>>()?;
        if self.is_full {
            return Ok(Geography::full());
        }
        Ok(union(points, lines, polygons, &|_| true)?)
    }
}

impl Error {
    /// Names the shape that the error is about, if there are several.
    fn at(self, several: bool, place: std::fmt::Arguments<'_>) -> Error {
        if several {
            Error(format!("{}; in {place}", self.0))
        } else {
            self
        }
    }
}

fn close(ring: &mut Vec<Degrees>) {
    if ring.first() != ring.last() {
        ring.extend(ring.first().copied());
    }
}

/// The points at places on the map. If `planar`, there are more of them where that is needed to
/// follow the straight line between two.
fn to_points(vertices: &[Degrees], planar: bool) -> Result<Vec<Point>, Error> {
    let points = vertices.iter().map(|&vertex| point(vertex, ""));
    let points: Vec<Point> = points.collect::<Result<_, Error>>()?;
    if !planar {
        return Ok(points);
    }
    let mut all: Vec<Point> = points.first().copied().into_iter().collect();
    for (places, ends) in vertices.windows(2).zip(points.windows(2)) {
        if (places[0][0] - places[1][0]).abs() > 360.0 {
            return Err(Error(
                "Longitude difference between consecutive points should not exceed 360".to_owned(),
            ));
        }
        planar::from_map([places[0], places[1]], [ends[0], ends[1]], &mut all);
    }
    Ok(all)
}

/// Whether a closed ring goes clockwise around what is in it on the map.
fn is_clockwise(ring: &[Degrees]) -> bool {
    let [x, y] = ring[0];
    let cross = |ends: &[Degrees]| {
        let [[ax, ay], [bx, by]] = [ends[0], ends[1]];
        (ax - x) * (by - y) - (bx - x) * (ay - y)
    };
    ring.windows(2).map(cross).sum::<f64>() < 0.0
}

/// The point at a longitude and a latitude; `hint` ends the error for a wrong latitude.
pub(super) fn point(place: Degrees, hint: &str) -> Result<Point, Error> {
    check_place(place, hint)?;
    let [longitude, latitude] = place;
    let longitude = longitude % 720.0;
    let longitude = longitude - (longitude / 360.0).round_ties_even() * 360.0;
    Ok(Point::from_degrees(longitude, latitude))
}

/// Checks that there is such a place, as [`point`] does.
pub(super) fn check_place([longitude, latitude]: Degrees, hint: &str) -> Result<(), Error> {
    for (name, value) in [("latitude", latitude), ("longitude", longitude)] {
        if !value.is_finite() {
            let kind = if value.is_nan() { "NaN" } else { "+-inf" };
            return Err(Error(format!("Value of {name} cannot be {kind}")));
        }
    }
    if !(-90.0..=90.0).contains(&latitude) {
        return Err(Error(format!(
            "Latitude must be between -90 and 90 degrees. Actual value was {}{hint}",
            degrees_text(latitude)
        )));
    }
    if (longitude * f64::EPSILON).to_radians().abs() * EARTH_RADIUS > 1e-3 {
        return Err(Error(format!(
            "Longitude value {} results in precision loss of more than 1mm",
            format_g(longitude, 6, false, false)
        )));
    }
    Ok(())
}

/// The first edge between consecutive vertices that has no single shortest way.
fn antipodal_edge(vertices: &[Point]) -> Option<usize> {
    let mut edges = vertices.windows(2);
    edges.position(|edge| edge[0].angle(-edge[1]) <= SNAP_RADIUS)
}

/// Checks the vertices of a line and adds one in the middle of each edge that is too long.
///
/// # Errors
///
/// [`Error`] if there are fewer than two vertices or an edge has no single shortest way.
pub fn line(vertices: Vec<Point>) -> Result<Vec<Point>, Error> {
    if vertices.len() < 2 {
        return Err(Error(format!(
            "Linestring should have at least two points, but had {} point{}",
            vertices.len(),
            if vertices.is_empty() { "s" } else { "" }
        )));
    }
    if let Some(at) = antipodal_edge(&vertices) {
        return Err(Error(format!(
            "Invalid linestring: Vertices {at} and {} are antipodal",
            at + 1
        )));
    }
    Ok(split_long_edges(vertices))
}

fn split_long_edges(vertices: Vec<Point>) -> Vec<Point> {
    let is_long = |edge: &[Point]| edge[0].angle(edge[1]) >= MAX_EDGE;
    if !vertices.windows(2).any(is_long) {
        return vertices;
    }
    let mut split = Vec::with_capacity(vertices.len() + 1);
    for edge in vertices.windows(2) {
        split.push(edge[0]);
        if is_long(edge) {
            split.push((edge[0] + edge[1]).normalize());
        }
    }
    split.extend(vertices.last());
    split
}

/// On which side of its rings a polygon is.
#[derive(Clone, Copy)]
enum Inside<'a> {
    /// On the smaller side of the first one.
    Smaller,
    /// To the left of all.
    Left,
    /// On the side that each goes around on a map, which is the right one of a clockwise ring.
    OnMap { clockwise: &'a [bool] },
}

impl Inside<'_> {
    /// The loop of the ring at a position, with what the ring encloses on the inside.
    fn outline(self, at: usize, ring: Loop) -> Loop {
        match self {
            Inside::Smaller => ring.normalized(),
            // A hole goes around what is outside of it.
            Inside::Left if at > 0 => ring.inverted(),
            Inside::OnMap { clockwise } if clockwise[at] => ring.inverted(),
            Inside::Left | Inside::OnMap { .. } => ring,
        }
    }
}

/// Checks the closed rings of a polygon, the first of which is the outer one, and builds it.
/// If `oriented`, its inside is to the left of the rings; otherwise it is on the smaller side of
/// the first ring.
///
/// # Errors
///
/// [`Error`] if a ring is not closed, too short or crosses itself, or if the rings cross or are
/// not one outer ring with holes in it.
pub fn polygon(rings: Vec<Vec<Point>>, oriented: bool) -> Result<Polygon, Error> {
    polygon_with(
        rings,
        if oriented {
            Inside::Left
        } else {
            Inside::Smaller
        },
    )
}

fn polygon_with(rings: Vec<Vec<Point>>, inside: Inside<'_>) -> Result<Polygon, Error> {
    if rings.first().is_none_or(Vec::is_empty) {
        return if rings.is_empty() {
            Ok(Polygon::default())
        } else {
            Err(Error("Polygon shell may not be empty".to_owned()))
        };
    }
    let several = rings.len() > 1;
    let rings: Vec<Vec<Point>> = rings
        .into_iter()
        .enumerate()
        .filter(|(_, ring)| !ring.is_empty())
        .map(|(at, vertices)| {
            ring(vertices).map_err(|error| error.at(several, format_args!("loop {}", at + 1)))
        })
        .collect::<Result<_, Error>>()?;
    if rings.len() == 1 {
        return Ok(build(rings, inside));
    }
    let Some(error) = nesting_error(&rings, inside) else {
        return Ok(build(rings, inside));
    };
    // Rings may touch at a vertex of one of them, which rounding can put on the wrong side of the
    // other. Snapping makes it a vertex of both.
    let snapped = snap_rings(&rings)?;
    if nesting_error(&snapped, inside).is_none() {
        return Ok(build(snapped, inside));
    }
    Err(Error(error))
}

/// The polygon with the places that closed rings go around an odd number of times. There is none if
/// the outer ring is empty or an edge has no single shortest way.
fn repaired(rings: &[Vec<Point>]) -> Option<Polygon> {
    if rings.first().is_none_or(Vec::is_empty) {
        return None;
    }
    let mut edges: Vec<Edge> = Vec::new();
    for ring in rings {
        if antipodal_edge(ring).is_some() {
            return None;
        }
        let ring = split_long_edges(ring.clone());
        edges.extend(ring.windows(2).map(|ends| [ends[0], ends[1]]));
    }
    enclosed(&edges, Snapping::within(SNAP_RADIUS), &|_| true).ok()
}

fn build(rings: Vec<Vec<Point>>, inside: Inside<'_>) -> Polygon {
    let loops = rings.into_iter().map(Loop::new);
    if matches!(inside, Inside::Left) {
        return Polygon::from_oriented(loops.collect());
    }
    let outlines = loops.enumerate().map(|(at, ring)| inside.outline(at, ring));
    Polygon::from_nested(outlines.collect())
}

/// Moves vertices of one ring onto the others where they are nearly there.
fn snap_rings(rings: &[Vec<Point>]) -> Result<Vec<Vec<Point>>, Unfinished> {
    let edges: Vec<Edge> = rings.iter().flat_map(|ring| closed_edges(ring)).collect();
    let mut chains = snap_edges(&edges, Snapping::within(SNAP_RADIUS), &|_| true)?.into_iter();
    let snapped = rings.iter().map(|ring| {
        let mut vertices: Vec<Point> = Vec::with_capacity(ring.len());
        for chain in chains.by_ref().take(ring.len()) {
            vertices.extend(&chain[..chain.len() - 1]);
        }
        vertices
    });
    // A ring that collapses is left as it was, so that its error stays.
    let snapped = snapped.zip(rings).map(|(snapped, ring)| {
        if snapped.len() < 3 {
            ring.clone()
        } else {
            snapped
        }
    });
    Ok(snapped.collect())
}

fn closed_edges(ring: &[Point]) -> impl Iterator<Item = Edge> + '_ {
    let next = ring.iter().cycle().skip(1);
    ring.iter().zip(next).map(|(&from, &to)| [from, to])
}

/// Why several rings are not an outer one and holes in it.
fn nesting_error(rings: &[Vec<Point>], inside: Inside<'_>) -> Option<String> {
    let loops: Vec<Loop> = rings.iter().cloned().map(Loop::new).collect();
    // The inside of the outer ring, and what each hole takes away.
    let outlines: Vec<Loop> = loops
        .iter()
        .enumerate()
        .map(|(at, each)| inside.outline(at, each.clone()))
        .collect();
    let contains = |a: usize, b: usize| a != b && outlines[a].contains_nested(&outlines[b]);
    let count = rings.len();
    let around = |of: usize| (0..count).filter(move |&at| contains(at, of));
    let is_larger_half = |at: usize| outlines[at].area() > 2.0 * std::f64::consts::PI;
    for a in 0..count {
        for b in a + 1..count {
            if !contains(a, b) || !contains(b, a) {
                continue;
            }
            if is_larger_half(a) == is_larger_half(b) {
                return Some("Two loops whose union is the entire sphere detected".to_owned());
            }
            if a == 0 {
                return Some(INSIDE_ON_THE_RIGHT.to_owned());
            }
        }
    }
    let to_the_left: Vec<Vec<Point>> = (0..count)
        .map(|at| {
            let is_reversed = !matches!(inside, Inside::Left)
                && (loops[at].contains_origin() != outlines[at].contains_origin())
                    != (around(at).count() % 2 == 1);
            let mut ring = rings[at].clone();
            if is_reversed {
                // The first vertex stays the first.
                ring[1..].reverse();
            }
            ring
        })
        .collect();
    if let Some(error) = crossing_error(&to_the_left) {
        return Some(error);
    }
    if let Some(outer) = around(0).next() {
        return Some(format!(
            "Polygon's first loop must be shell. It is nested in loop {}",
            outer + 1
        ));
    }
    (1..count)
        .find_map(|hole| match around(hole).count() {
            0 => Some(format!(
                "Polygon should have only one shell, holes must be inside the shell. Polygon \
                 hole {hole} is outside of the shell"
            )),
            1 => None,
            depth => Some(format!(
                "Polygon should not have nested shells or holes. Hole {hole} has nesting depth \
                 {depth}"
            )),
        })
        .or_else(|| orientation_error(&to_the_left))
}

/// Checks the vertices of a closed ring, and returns them without the last one, which repeats
/// the first.
fn ring(mut vertices: Vec<Point>) -> Result<Vec<Point>, Error> {
    if vertices.len() < 4 {
        return Err(Error(format!(
            "Polygon loop should have at least four vertices, but only had {}",
            vertices.len()
        )));
    }
    if vertices.first() != vertices.last() {
        return Err(Error(
            "Polygon loop should be a closed ring (last point the same as first)".to_owned(),
        ));
    }
    if let Some(at) = antipodal_edge(&vertices) {
        return Err(Error(format!(
            "Invalid polygon loop: Vertices {at} and {} are antipodal",
            at + 1
        )));
    }
    vertices.dedup();
    let unique = (vertices.len() - 1).max(1);
    if unique < 3 {
        return Err(Error(format!(
            "Polygon loop should have at least 3 unique vertices, but only had {unique}"
        )));
    }
    vertices.pop();
    if let Some(error) = Loop::error(&vertices) {
        return Err(Error(format!("Invalid polygon loop: {error}")));
    }
    vertices.push(vertices[0]);
    let mut vertices = split_long_edges(vertices);
    vertices.pop();
    Ok(vertices)
}

/// The union of points, lines and polygons, each of which has passed the checks of [`line()`] or
/// [`polygon`].
///
/// # Errors
///
/// [`Unfinished`] if edges cross too often or `goes_on` says no.
pub fn union(
    points: Vec<Point>,
    lines: Vec<Vec<Point>>,
    polygons: Vec<Polygon>,
    goes_on: GoesOn<'_>,
) -> Result<Geography, Unfinished> {
    if lines.is_empty() && polygons.is_empty() && points.len() < 2 {
        let polygon = Polygon::default();
        return Ok(Geography::from_normal(points, lines, polygon));
    }
    let of_lines = (!lines.is_empty()).then(|| Region::new(&[], &lines, Polygon::default()));
    let of_points = (!points.is_empty()).then(|| Region::new(&points, &[], Polygon::default()));
    let of_polygons =
        union_of_polygons(polygons, goes_on)?.map(|polygon| Region::new(&[], &[], polygon));
    // BigQuery takes only polygons together with the others as S2 does it, which snaps all edges.
    let snapping = Snapping::within(SNAP_RADIUS);
    let snapping =
        snapping.with_edges(of_polygons.is_some() && (of_lines.is_some() || of_points.is_some()));
    // The order decides which vertices lines have where they pass points, and so the order of
    // their parts.
    let mut regions = of_lines.into_iter().chain(of_polygons).chain(of_points);
    let first = regions.next().unwrap_or_default();
    let second = regions.next().unwrap_or_default();
    let mut union: Geography = union_of_two(&first, &second, snapping, goes_on)?.into();
    for region in regions {
        union = union_of_two(&union.region(), &region, snapping, goes_on)?.into();
    }
    Ok(union)
}

/// Takes the two polygons with the fewest vertices together until one is left, which decides in
/// what order its rings come and where they start. A union counts as many vertices as the polygons
/// in it had.
fn union_of_polygons(
    polygons: Vec<Polygon>,
    goes_on: GoesOn<'_>,
) -> Result<Option<Polygon>, Unfinished> {
    let count = |polygon: &Polygon| -> usize {
        let loops = polygon.loops().iter();
        loops.map(|each| each.vertices().len()).sum()
    };
    let mut queue: BTreeMap<(usize, usize), Polygon> = polygons
        .into_iter()
        .enumerate()
        .map(|(at, polygon)| ((count(&polygon), at), polygon))
        .collect();
    let mut next = queue.len();
    loop {
        let Some(((of_first, _), first)) = queue.pop_first() else {
            return Ok(None);
        };
        let Some(((of_second, _), second)) = queue.pop_first() else {
            return Ok(Some(first));
        };
        let [first, second] = [first, second].map(|polygon| Region::new(&[], &[], polygon));
        let snapping = Snapping::within(SNAP_RADIUS);
        let polygon = union_of_two(&first, &second, snapping, goes_on)?.polygon;
        queue.insert((of_first + of_second, next), polygon);
        next += 1;
    }
}

fn union_of_two(
    a: &Region,
    b: &Region,
    snapping: Snapping,
    goes_on: GoesOn<'_>,
) -> Result<Overlay, Unfinished> {
    let boundaries = Boundaries {
        polygons: PolygonModel::SemiOpen,
        lines: LineModel::Closed,
    };
    overlay(Operation::Union, a, b, boundaries, snapping, goes_on)
}
