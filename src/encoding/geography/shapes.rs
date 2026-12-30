//! Makes geographies of coordinates: the checks that BigQuery does on each shape, and the union
//! that puts the shapes in normal form.

use super::sphere::overlay::{
    Boundaries, LineModel, Operation, Overlay, PolygonModel, Region, overlay, snap_edges,
};
use super::sphere::polygon::{
    INSIDE_ON_THE_RIGHT, Loop, Polygon, crossing_error, orientation_error,
};
use super::sphere::{EARTH_RADIUS, Edge, Point};
use super::{Error, Geography, degrees_text};
use crate::encoding::double::format_g;

/// Vertices nearer to each other than this become one: a micrometer on the earth, in radians.
pub const SNAP_RADIUS: f64 = 1e-6 / EARTH_RADIUS;

/// Edges at least as long as this get a vertex in the middle.
const MAX_EDGE: f64 = 0.75 * std::f64::consts::PI;

/// A longitude and a latitude in degrees.
pub(super) type Degrees = [f64; 2];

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
}

impl Shapes {
    /// The union of the shapes. If `oriented`, the inside of a polygon is to the left of its
    /// rings; otherwise it is on the smaller side of the first one.
    pub(super) fn union(self, oriented: bool) -> Result<Geography, Error> {
        let (points, lines, polygons) = (
            self.points.len() > 1,
            self.lines.len() > 1,
            self.polygons.len() > 1,
        );
        let in_line = |error: Error, position: usize| {
            error.at(lines, format_args!("linestring at position {position}"))
        };
        let in_polygon = |error: Error, position: usize| {
            error.at(polygons, format_args!("polygon at position {position}"))
        };
        // All coordinates are converted before any shape is checked.
        let to_point = |(at, &degrees): (usize, &Degrees)| {
            point(degrees, "").map_err(|error| error.at(points, format_args!("point {}", at + 1)))
        };
        let points: Vec<Point> = self
            .points
            .iter()
            .enumerate()
            .map(to_point)
            .collect::<Result<_, _>>()?;
        let lines = self
            .lines
            .iter()
            .map(|(position, vertices)| match to_points(vertices) {
                Ok(vertices) => Ok((*position, vertices)),
                Err(error) => Err(in_line(error, *position)),
            })
            .collect::<Result<Vec<_>, _>>()?;
        let polygons = self
            .polygons
            .iter()
            .map(
                |(position, rings)| match rings.iter().map(|ring| to_points(ring)).collect() {
                    Ok(rings) => Ok((*position, rings)),
                    Err(error) => Err(in_polygon(error, *position)),
                },
            )
            .collect::<Result<Vec<_>, _>>()?;
        let lines: Vec<Vec<Point>> = lines
            .into_iter()
            .map(|(position, vertices)| line(vertices).map_err(|error| in_line(error, position)))
            .collect::<Result<_, _>>()?;
        let polygons: Vec<Polygon> = polygons
            .into_iter()
            .map(|(position, rings)| {
                polygon(rings, oriented).map_err(|error| in_polygon(error, position))
            })
            .collect::<Result<_, _>>()?;
        if self.is_full {
            return Ok(Geography::full());
        }
        Ok(union(points, lines, polygons))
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

fn to_points(vertices: &[Degrees]) -> Result<Vec<Point>, Error> {
    vertices.iter().map(|&vertex| point(vertex, "")).collect()
}

/// The point at a longitude and a latitude; `hint` ends the error for a wrong latitude.
pub(super) fn point([longitude, latitude]: Degrees, hint: &str) -> Result<Point, Error> {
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
    let longitude = longitude % 720.0;
    let longitude = longitude - (longitude / 360.0).round_ties_even() * 360.0;
    Ok(Point::from_degrees(longitude, latitude))
}

fn is_antipodal([a, b]: [Point; 2]) -> bool {
    a.angle(-b) <= SNAP_RADIUS
}

/// Checks the vertices of a line and adds one in the middle of each edge that is too long.
///
/// # Errors
///
/// [`Error`] if there are fewer than two vertices or an edge has no single shortest way.
pub fn line(vertices: Vec<Point>) -> Result<Vec<Point>, Error> {
    if vertices.len() < 2 {
        return Err(Error(format!(
            "Linestring should have at least two points, but had {} point",
            vertices.len()
        )));
    }
    for (at, edge) in vertices.windows(2).enumerate() {
        if is_antipodal([edge[0], edge[1]]) {
            return Err(Error(format!(
                "Invalid linestring: Vertices {at} and {} are antipodal",
                at + 1
            )));
        }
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

/// Checks the closed rings of a polygon, the first of which is the outer one, and builds it.
/// If `oriented`, its inside is to the left of the rings; otherwise it is on the smaller side of
/// the first ring.
///
/// # Errors
///
/// [`Error`] if a ring is not closed, too short or crosses itself, or if the rings cross or are
/// not one outer ring with holes in it.
pub fn polygon(rings: Vec<Vec<Point>>, oriented: bool) -> Result<Polygon, Error> {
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
        .collect::<Result<_, _>>()?;
    if rings.len() == 1 {
        return Ok(build(rings, oriented));
    }
    let Some(error) = nesting_error(&rings, oriented) else {
        return Ok(build(rings, oriented));
    };
    // Rings may touch at a vertex of one of them, which rounding can put on the wrong side of the
    // other. Snapping makes it a vertex of both.
    let snapped = snap_rings(&rings);
    if nesting_error(&snapped, oriented).is_none() {
        return Ok(build(snapped, oriented));
    }
    Err(Error(error))
}

fn build(rings: Vec<Vec<Point>>, oriented: bool) -> Polygon {
    let loops = rings.into_iter().map(Loop::new);
    if oriented {
        Polygon::from_oriented(loops.collect())
    } else {
        Polygon::from_nested(loops.map(Loop::normalized).collect())
    }
}

/// Moves vertices of one ring onto the others where they are nearly there.
fn snap_rings(rings: &[Vec<Point>]) -> Vec<Vec<Point>> {
    let edges: Vec<Edge> = rings.iter().flat_map(|ring| closed_edges(ring)).collect();
    let mut chains = snap_edges(&edges, SNAP_RADIUS).into_iter();
    let snapped = rings.iter().map(|ring| {
        let mut vertices: Vec<Point> = Vec::with_capacity(ring.len());
        for chain in chains.by_ref().take(ring.len()) {
            vertices.extend(&chain[..chain.len() - 1]);
        }
        vertices
    });
    // A ring that collapses is left as it was, so that its error stays.
    snapped
        .zip(rings)
        .map(|(snapped, ring)| {
            if snapped.len() < 3 {
                ring.clone()
            } else {
                snapped
            }
        })
        .collect()
}

fn closed_edges(ring: &[Point]) -> impl Iterator<Item = Edge> + '_ {
    let next = ring.iter().cycle().skip(1);
    ring.iter().zip(next).map(|(&from, &to)| [from, to])
}

/// Why several rings are not an outer one and holes in it.
fn nesting_error(rings: &[Vec<Point>], oriented: bool) -> Option<String> {
    let loops: Vec<Loop> = rings.iter().cloned().map(Loop::new).collect();
    // The inside of the outer ring, and what each hole takes away.
    let outlines: Vec<Loop> = loops
        .iter()
        .enumerate()
        .map(|(at, each)| match (oriented, at) {
            (false, _) => each.clone().normalized(),
            (true, 0) => each.clone(),
            (true, _) => each.clone().inverted(),
        })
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
            let is_reversed = !oriented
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
    vertices.dedup();
    let unique = (vertices.len() - 1).max(1);
    if unique < 3 {
        return Err(Error(format!(
            "Polygon loop should have at least 3 unique vertices, but only had {unique}"
        )));
    }
    vertices.pop();
    let antipodal = (0..unique)
        .map(|at| (at, (at + 1) % unique))
        .find(|&(at, next)| is_antipodal([vertices[at], vertices[next]]))
        .map(|(at, next)| format!("Vertices {at} and {next} are antipodal"));
    if let Some(error) = antipodal.or_else(|| Loop::error(&vertices)) {
        return Err(Error(format!("Invalid polygon loop: {error}")));
    }
    vertices.push(vertices[0]);
    let mut vertices = split_long_edges(vertices);
    vertices.pop();
    Ok(vertices)
}

/// The union of points, lines and polygons, each of which has passed the checks of [`line()`] or
/// [`polygon`].
pub fn union(points: Vec<Point>, lines: Vec<Vec<Point>>, polygons: Vec<Polygon>) -> Geography {
    if lines.is_empty() && polygons.is_empty() && points.len() < 2 {
        return Geography::from_normal(points, lines, Polygon::default());
    }
    let of_lines = (!lines.is_empty()).then(|| Region::new(&[], &lines, Polygon::default()));
    let of_points = (!points.is_empty()).then(|| Region::new(&points, &[], Polygon::default()));
    let polygons = polygons.into_iter();
    // The order decides which vertices lines have where they pass points, and so the order of
    // their parts.
    let mut regions = of_lines
        .into_iter()
        .chain(polygons.map(|polygon| Region::new(&[], &[], polygon)))
        .chain(of_points);
    let first = regions.next().unwrap_or_default();
    let second = regions.next().unwrap_or_default();
    regions
        .fold(union_of_two(&first, &second), |union, region| {
            union_of_two(&Geography::from(union).region(), &region)
        })
        .into()
}

fn union_of_two(a: &Region, b: &Region) -> Overlay {
    let boundaries = Boundaries {
        polygons: PolygonModel::SemiOpen,
        lines: LineModel::Closed,
    };
    overlay(Operation::Union, a, b, boundaries, SNAP_RADIUS)
}
