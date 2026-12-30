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
//! Edges that are straight lines on a map with longitude and latitude as its axes, as GeoJSON
//! has them. On the sphere they become several edges that are at most 10 m away.

use super::shapes::Degrees;
use super::sphere::distance::{ChordAngle, interpolate};
use super::sphere::{EARTH_RADIUS, Point};

/// How far an edge may be from the one that it stands for, in radians, times a factor that S2
/// found for what [`error`] misses.
const TOLERANCE: f64 = 10.0 / EARTH_RADIUS * 0.838_299_925_698_885_1;

/// The distance along two edges at which they are compared, which is where they are most apart
/// if that is not in the middle.
const COMPARED_AT: f64 = 0.312_156_910_822_483_1;

/// How far an edge on the map between two places is from the shortest way between them.
fn error([from, to]: [Degrees; 2], [a, b]: [Point; 2]) -> ChordAngle {
    if a.dot(b) < -1e-14 {
        // The comparison does not tell enough about an edge longer than a quarter of the circle.
        return ChordAngle::INFINITY;
    }
    let between =
        |t: f64| ChordAngle::between(interpolate([a, b], t), to_point(on_map([from, to], t)));
    let [first, second] = [between(COMPARED_AT), between(1.0 - COMPARED_AT)];
    if first < second { second } else { first }
}

fn is_near_enough(places: [Degrees; 2], ends: [Point; 2]) -> bool {
    error(places, ends) <= ChordAngle::from_radians(TOLERANCE)
}

fn on_map([from, to]: [Degrees; 2], t: f64) -> Degrees {
    [0, 1].map(|axis| (1.0 - t) * from[axis] + t * to[axis])
}

/// The point at a place on the map, which may be more than once around the sphere.
fn to_point([longitude, latitude]: Degrees) -> Point {
    let turns = (longitude / 360.0).round_ties_even();
    Point::from_degrees(longitude - turns * 360.0, latitude)
}

fn to_place(point: Point) -> Degrees {
    [point.longitude(), point.latitude()]
}

/// Appends the vertices after `a` of the way from `a` to `b` that is straight on the map between
/// their places.
pub(super) fn from_map(places: [Degrees; 2], [a, b]: [Point; 2], vertices: &mut Vec<Point>) {
    if is_near_enough(places, [a, b]) {
        vertices.push(b);
        return;
    }
    let middle = on_map(places, 0.5);
    let point = to_point(middle);
    from_map([places[0], middle], [a, point], vertices);
    from_map([middle, places[1]], [point, b], vertices);
}

/// The places on the map of the vertices of a line, with more of them where the shortest way is
/// not straight there. Longitudes go on beyond 180 degrees where an edge crosses it.
pub(super) fn to_map(vertices: &[Point]) -> Vec<Degrees> {
    let mut places: Vec<Degrees> = vertices
        .first()
        .map(|&start| to_place(start))
        .into_iter()
        .collect();
    for edge in vertices.windows(2) {
        let from = places[places.len() - 1];
        append_to_map(from, [edge[0], edge[1]], to_place(edge[1]), &mut places);
    }
    places
}

/// A place with its longitude some times around the sphere, if that is nearer to another place.
fn nearest_turn(from: Degrees, [longitude, latitude]: Degrees) -> Degrees {
    let way = longitude - from[0];
    if way.abs() <= 180.0 {
        return [longitude, latitude];
    }
    let turns = (way / 360.0).round_ties_even();
    [from[0] + (way - turns * 360.0), latitude]
}

fn append_to_map(from: Degrees, [a, b]: [Point; 2], to: Degrees, places: &mut Vec<Degrees>) {
    let to = nearest_turn(from, to);
    if is_near_enough([from, to], [a, b]) {
        places.push(to);
        return;
    }
    let middle = (a + b).normalize();
    append_to_map(from, [a, middle], to_place(middle), places);
    append_to_map(places[places.len() - 1], [middle, b], to, places);
}
