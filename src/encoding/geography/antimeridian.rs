//! Cuts geographies at the longitude of 180 degrees, where the map of GeoJSON ends.

use std::f64::consts::PI;

use super::shapes::Degrees;
use super::sphere::overlay::{
    Boundaries, LineModel, Operation, PolygonModel, Region, Snapping, overlay,
};
use super::sphere::polygon::{Loop, Polygon};
use super::sphere::{Edge, Point};
use super::{Geography, SNAP_RADIUS, planar};

/// The ring around the whole map.
pub(super) const AROUND_MAP: [Degrees; 5] = [
    [180.0, 90.0],
    [-180.0, 90.0],
    [-180.0, -90.0],
    [180.0, -90.0],
    [180.0, 90.0],
];

/// How far from the antimeridian the edges of the cut meet the equator, in radians. It follows
/// from where BigQuery cuts steep lines.
const HALF_WIDTH: f64 = 8.0 * f64::EPSILON;

/// More than the coordinates of a pole, of points at 180 degrees and of those on the edge of the
/// cut are off.
const ERROR: f64 = 1e-14;

/// Whether a point is at the longitude of 180 degrees or at a pole.
fn is_there(Point([x, y, _]): Point) -> bool {
    x <= ERROR && y.abs() <= ERROR
}

/// Whether a point is at the longitude of 180 degrees and not at a pole.
fn is_beside_cut(point: Point) -> bool {
    is_there(point) && !is_pole(to_place(point))
}

/// Whether a line or an edge of the polygon has a place at the longitude of 180 degrees or at a
/// pole.
pub(super) fn is_reached_by(geography: &Geography) -> bool {
    let reaches = |[a, b]: Edge| {
        let [Point([ax, ay, _]), Point([bx, by, _])] = [a, b];
        is_there(a)
            || is_there(b)
            || (ay > 0.0) != (by > 0.0) && (ax * by - bx * ay) / (by - ay) <= ERROR
    };
    let mut lines = geography.lines.iter().flat_map(|line| line.windows(2));
    let loops = geography.polygon.loops();
    lines.any(|ends| reaches([ends[0], ends[1]]))
        || loops.iter().flat_map(Loop::oriented_edges).any(reaches)
}

/// Whether a polygon that does not have [an edge there](is_reached_by) has the longitude of 180
/// degrees inside.
pub(super) fn is_inside(polygon: &Polygon) -> bool {
    polygon.contains(Point([-1.0, 0.0, 0.0]))
}

/// The geography without what is at the longitude of 180 degrees, except for points; `None` if
/// it is not known what BigQuery makes of it.
pub(super) fn cut(geography: &Geography) -> Option<Geography> {
    let at_equator = |longitude: f64| Point([longitude.cos(), longitude.sin(), 0.0]);
    let gap = Loop::new(vec![
        north_pole(),
        at_equator(PI - HALF_WIDTH),
        Point::from_degrees(180.0, -90.0),
        at_equator(HALF_WIDTH - PI),
    ]);
    let gap = Region::new(&[], &[], Polygon::from_parts(vec![gap]));
    let boundaries = Boundaries {
        polygons: PolygonModel::Closed,
        lines: LineModel::Closed,
    };
    let without_gap = |region: &Region| {
        let snapping = Snapping::within(0.0);
        let operation = Operation::Difference;
        overlay(operation, region, &gap, boundaries, snapping, &|_| true).ok()
    };
    let lines = without_gap(&Region::new(&[], &geography.lines, Polygon::default()))?.lines;
    let areas = without_gap(&Region::new(&[], &[], geography.polygon.clone()))?;
    let mut rings = areas.polygon.loops().iter().map(|ring| {
        let mut vertices: Vec<Point> = ring.oriented_vertices().collect();
        vertices.extend_from_within(..2);
        vertices
    });
    let is_at_pole = |line: &Vec<Point>| line.iter().all(|&vertex| is_pole(to_place(vertex)));
    // SHORTCUT: Near the poles, where the cut is thinner than the error that S2 allows for a
    // crossing, BigQuery's answers follow no known rule if a corner is on the cut. To find it
    // needs more measurements of such corners.
    if lines.iter().any(|line| has_corner_in_cut(line))
        || rings.any(|ring| has_corner_in_cut(&ring))
        || lines.iter().chain(&areas.lines).any(is_at_pole)
    {
        return None;
    }
    let points = geography.points.clone();
    Some(Geography::from_normal(points, lines, areas.polygon))
}

/// Whether a line leads over the cut and has another vertex there than the two crossings.
fn has_corner_in_cut(line: &[Point]) -> bool {
    line.windows(3).any(|part| {
        let is_west = part.iter().filter(|at| at.longitude() < 0.0).count();
        part.iter().all(|&at| is_beside_cut(at)) && (1..3).contains(&is_west)
    })
}

fn north_pole() -> Point {
    Point::from_degrees(180.0, 90.0)
}

fn to_place(point: Point) -> Degrees {
    [point.longitude(), point.latitude()]
}

fn is_pole([_, latitude]: Degrees) -> bool {
    latitude.abs() == 90.0
}

/// The places on the map of the vertices of a line of a geography that has been [`cut`].
pub(super) fn line_to_map(vertices: &[Point]) -> Vec<Degrees> {
    at_poles(&on_one_side(planar::to_map(vertices)))
}

/// The places on the map of the vertices of a ring of a geography that has been [`cut`], with the
/// first one again at the end.
pub(super) fn ring_to_map(ring: &Loop) -> Vec<Degrees> {
    let mut vertices: Vec<Point> = ring.oriented_vertices().collect();
    let count = vertices.len();
    let leads_over_pole = |&at: &usize| {
        let [before, after] = [at + count - 1, at + 1].map(|other| vertices[other % count]);
        vertices[at] == north_pole() && is_beside_cut(before) && is_beside_cut(after)
    };
    if let Some(start) = (0..count).find(leads_over_pole) {
        vertices.rotate_left(start);
    }
    vertices.push(vertices[0]);
    let mut places = on_one_side(planar::to_map(&vertices));
    places.pop();
    if is_pole(places[0]) {
        let is_same = |place: &&Degrees| place[1] == places[0][1];
        let before_start = places.iter().rev().take_while(is_same).count();
        places.rotate_right(before_start);
    }
    let mut places = at_poles(&places);
    places.push(places[0]);
    places
}

/// Brings longitudes into the range from -180 to 180. Near the poles the cut is thinner than the
/// error that S2 allows for a crossing, so that an edge can still lead over it. Such an edge is on
/// the side to which it leads, and it is only one place if it is short.
fn on_one_side(mut places: Vec<Degrees>) -> Vec<Degrees> {
    for [longitude, _] in &mut places {
        if longitude.abs() > 180.0 {
            *longitude -= 360.0 * (*longitude / 360.0).round_ties_even();
        }
    }
    let mut at = 0;
    while at + 1 < places.len() {
        let [from, to] = [places[at], places[at + 1]];
        if (to[0] - from[0]).abs() > 180.0 && !is_pole(from) && !is_pole(to) {
            places[at][0] = to[0];
            let [a, b] = [from, to].map(|[_, latitude]| Point::from_degrees(180.0, latitude));
            if a.angle(b) <= SNAP_RADIUS {
                places[at][1] = f64::midpoint(from[1], to[1]);
                places.remove(at + 1);
            }
        }
        at += 1;
    }
    places
}

/// A pole has every longitude. A line comes to it at that of the vertex before and leaves it at
/// that of the vertex after it; the last vertex of a line is the one before its first.
fn at_poles(places: &[Degrees]) -> Vec<Degrees> {
    let mut on_map = Vec::with_capacity(places.len() + 1);
    let mut start = 0;
    for run in places.chunk_by(|a, b| is_pole(*a) && a[1] == b[1]) {
        let end = start + run.len();
        if is_pole(run[0]) {
            let before = places[(start + places.len() - 1) % places.len()];
            let after = places[end % places.len()];
            on_map.extend([before, after].map(|[longitude, _]| [longitude, run[0][1]]));
        } else {
            on_map.extend(run);
        }
        start = end;
    }
    on_map
}
