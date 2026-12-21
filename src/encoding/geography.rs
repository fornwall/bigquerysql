//! `GEOGRAPHY` values of the kinds this crate represents, with BigQuery's
//! WKT text form.
//!
//! Coordinates are `[longitude, latitude]` pairs in degrees on the sphere.

use super::double::format_g;
use super::trim_ascii_space;
use crate::ascii::{EqIgnoreCase as _, is_space_char};

mod polygon;

const MAX_VERTICES: usize = 4096;

/// A `GEOGRAPHY` value: the empty set, a point, a line, a point with a line,
/// or a polygon.
#[derive(Clone, Debug, PartialEq)]
pub enum Geography {
    /// The empty geography, `GEOMETRYCOLLECTION EMPTY`.
    Empty,
    /// One point; the longitude is normalized to `[-180, 180]`.
    Point {
        /// Degrees east.
        longitude: f64,
        /// Degrees north, in `[-90, 90]`.
        latitude: f64,
    },
    /// A line through at least two distinct vertices, without repeated
    /// consecutive vertices.
    LineString(Vec<[f64; 2]>),
    /// A collection of a line and one point that is not on it.
    PointAndLine {
        /// The point.
        point: [f64; 2],
        /// The line's vertices, as in [`Geography::LineString`].
        line: Vec<[f64; 2]>,
    },
    /// The exterior ring followed by holes, without repeated closing vertices.
    /// Each boundary has the polygon interior on its left.
    Polygon(Vec<Vec<[f64; 2]>>),
}

/// Why text or coordinates give no [`Geography`].
#[derive(Debug)]
pub enum Error {
    /// BigQuery rejects the input; the message is BigQuery's.
    Invalid(String),
    /// The input may be valid, but not of a kind that [`Geography`]
    /// represents, such as multi-polygons or several lines.
    Unsupported,
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Invalid(message) => f.write_str(message),
            Self::Unsupported => {
                f.write_str("unsupported: GEOGRAPHY WKT requiring polygon or multi-shape topology")
            }
        }
    }
}

impl std::error::Error for Error {}

/// The point `ST_GEOGPOINT(longitude, latitude)` returns.
///
/// # Errors
///
/// [`Error::Invalid`] when a coordinate is not finite or the latitude is
/// outside `[-90, 90]`.
pub fn point(longitude: f64, latitude: f64) -> Result<Geography, Error> {
    let hint = "; check if longitude and latitude arguments order is correct";
    normalized([longitude, latitude], "ST_GeogPoint", hint).map(at)
}

fn at([longitude, latitude]: [f64; 2]) -> Geography {
    Geography::Point {
        longitude,
        latitude,
    }
}

/// `point` with its longitude in `[-180, 180]`.
fn normalized(
    [longitude, latitude]: [f64; 2],
    function: &str,
    order_hint: &str,
) -> Result<[f64; 2], Error> {
    for (name, value) in [("latitude", latitude), ("longitude", longitude)] {
        if !value.is_finite() {
            let kind = if value.is_nan() { "NaN" } else { "+-inf" };
            return Err(Error::Invalid(format!(
                "{function} failed: Value of {name} cannot be {kind}"
            )));
        }
    }
    if !(-90.0..=90.0).contains(&latitude) {
        return Err(Error::Invalid(format!(
            "{function} failed: Latitude must be between -90 and 90 degrees. Actual value was {}{order_hint}",
            format_g(latitude, 15, false, false)
        )));
    }
    let longitude = longitude % 720.0;
    let longitude = longitude - (longitude / 360.0).round_ties_even() * 360.0;
    Ok([longitude, latitude])
}

// SHORTCUT: polygon boundaries must lie inside a common hemisphere with a cosine
// margin of 0.01 to avoid ill-conditioned near-antipodal area calculations.
// Boundaries must be separated and nondegenerate. Replace the gnomonic projection
// guard with robust spherical topology, area, and vertex snapping before accepting
// other polygons or polygon collections. Oriented single-ring complements are
// supported; oriented holes require the exterior's smaller region to contain them.
// The projection maps great-circle edges to straight lines.
/// Parses WKT: `POINT`, `LINESTRING`, `POLYGON`, `GEOMETRYCOLLECTION`, or any
/// of them `EMPTY`, with keywords in any case.
///
/// A polygon's interior is on the left of its rings when `oriented`, as
/// `ST_GEOGFROMTEXT(text, oriented => TRUE)` reads it; otherwise it is the
/// smaller region each exterior ring encloses.
///
/// # Errors
///
/// [`Error::Invalid`] with BigQuery's message for invalid input, and
/// [`Error::Unsupported`] for input that [`Geography`] cannot
/// represent.
pub fn from_text(text: &str, oriented: bool) -> Result<Geography, Error> {
    from_text_at_depth(text, oriented, 0)
}

fn from_text_at_depth(text: &str, oriented: bool, depth: usize) -> Result<Geography, Error> {
    if depth > 64 {
        return Err(Error::Unsupported);
    }
    let text = trim_ascii_space(text);
    let body = text.trim_start_matches(|c: char| c.is_ascii_alphabetic());
    let kind = text[..text.len() - body.len()].to_ascii_uppercase();
    let body = trim_ascii_space(body);
    let parse: fn(&str, bool, usize) -> Result<Geography, Error> = match kind.as_str() {
        "POINT" => |body, _, _| parse_coordinate(body).map(at),
        "LINESTRING" => |body, _, _| parse_line(body),
        "POLYGON" => |body, oriented, depth| {
            polygon::from_text(body, oriented, depth != 0).map(Geography::Polygon)
        },
        "GEOMETRYCOLLECTION" => parse_collection,
        _ => return Err(Error::Unsupported),
    };
    if body.eq_ignore_case("EMPTY") {
        return Ok(Geography::Empty);
    }
    let body = body
        .strip_prefix('(')
        .and_then(|body| body.strip_suffix(')'))
        .ok_or(Error::Unsupported)?;
    parse(body, oriented, depth)
}

fn parse_line(body: &str) -> Result<Geography, Error> {
    let vertices = parse_vertices(body)?;
    if let [point] = vertices[..] {
        return if body.contains(',') {
            Ok(at(point))
        } else {
            Err(Error::Unsupported)
        };
    }
    validate_line(&vertices)?;
    Ok(Geography::LineString(vertices))
}

fn parse_collection(body: &str, oriented: bool, depth: usize) -> Result<Geography, Error> {
    let mut points = Vec::new();
    let mut lines = Vec::new();
    let mut start = 0;
    let mut nesting = 0_usize;
    for (index, byte) in body.bytes().chain(*b",").enumerate() {
        match byte {
            b'(' => nesting += 1,
            b')' => nesting = nesting.checked_sub(1).ok_or(Error::Unsupported)?,
            b',' if nesting == 0 => {
                match from_text_at_depth(&body[start..index], oriented, depth + 1)? {
                    Geography::Empty => {}
                    Geography::Point {
                        longitude,
                        latitude,
                    } => points.push([longitude, latitude]),
                    Geography::LineString(line) => lines.push(line),
                    Geography::PointAndLine { point, line } => {
                        points.push(point);
                        lines.push(line);
                    }
                    Geography::Polygon(_) => return Err(Error::Unsupported),
                }
                start = index + 1;
            }
            _ => {}
        }
    }
    points.dedup();
    if nesting != 0 || lines.len() > 1 || points.len() > 1 {
        return Err(Error::Unsupported);
    }
    Ok(match (points.pop(), lines.pop()) {
        (None, None) => Geography::Empty,
        (Some(point), None) => at(point),
        (None, Some(line)) => Geography::LineString(line),
        (Some(point), Some(line)) if line.contains(&point) => Geography::LineString(line),
        (Some(point), Some(line)) => {
            let is_on_great_circle = |edge: &[[f64; 2]]| {
                dot(vector(point), cross(vector(edge[0]), vector(edge[1]))).abs() < 1e-12
            };
            if line.windows(2).any(is_on_great_circle) {
                return Err(Error::Unsupported);
            }
            Geography::PointAndLine { point, line }
        }
    })
}

/// Reads `longitude latitude, ...` without repeating consecutive vertices.
fn parse_vertices(text: &str) -> Result<Vec<[f64; 2]>, Error> {
    if text.matches(',').count() >= MAX_VERTICES {
        return Err(Error::Unsupported);
    }
    let mut vertices = text
        .split(',')
        .map(parse_coordinate)
        .collect::<Result<Vec<_>, _>>()?;
    vertices.dedup();
    Ok(vertices)
}

fn parse_coordinate(text: &str) -> Result<[f64; 2], Error> {
    let mut coordinates = text
        .split(is_space_char)
        .filter(|coordinate| !coordinate.is_empty())
        .map(|coordinate| {
            let is_decimal = |c: u8| c.is_ascii_digit() || b"+-.eE".contains(&c);
            coordinate
                .parse::<f64>()
                .ok()
                .filter(|value| value.is_finite() && coordinate.bytes().all(is_decimal))
        });
    match (coordinates.next(), coordinates.next(), coordinates.next()) {
        (Some(Some(longitude)), Some(Some(latitude)), None) => {
            normalized([longitude, latitude], "ST_GeogFromText", "")
        }
        _ => Err(Error::Unsupported),
    }
}

fn vector([longitude, latitude]: [f64; 2]) -> [f64; 3] {
    let (sin_lon, cos_lon) = longitude.to_radians().sin_cos();
    let (sin_lat, cos_lat) = latitude.to_radians().sin_cos();
    [cos_lon * cos_lat, sin_lon * cos_lat, sin_lat]
}

fn dot(a: [f64; 3], b: [f64; 3]) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn cross(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

fn validate_line(vertices: &[[f64; 2]]) -> Result<(), Error> {
    for (index, edge) in vertices.windows(2).enumerate() {
        let a = vector(edge[0]);
        let b = vector(edge[1]);
        let normal = cross(a, b);
        if dot(normal, normal) < 1e-24 {
            return Err(Error::Unsupported);
        }
        for (next_index, next) in vertices[index + 1..].windows(2).enumerate() {
            let c = vector(next[0]);
            let d = vector(next[1]);
            let other_normal = cross(c, d);
            if next_index == 0 {
                if dot(normal, d).abs() < 1e-12 {
                    return Err(Error::Unsupported);
                }
                continue;
            }
            let sides = [
                dot(normal, c),
                dot(normal, d),
                dot(other_normal, a),
                dot(other_normal, b),
            ];
            if sides.iter().any(|value| value.abs() < 1e-12)
                || (sides[0].signum() != sides[1].signum()
                    && sides[2].signum() != sides[3].signum())
            {
                return Err(Error::Unsupported);
            }
        }
    }
    Ok(())
}

impl Geography {
    /// The WKT that `ST_ASTEXT` prints, with coordinates in C's `%.15g` form
    /// and polygon rings closed by repeating their first vertex.
    pub fn to_text(self) -> String {
        match self {
            Self::Empty => "GEOMETRYCOLLECTION EMPTY".to_owned(),
            Self::Point {
                longitude,
                latitude,
            } => {
                format!("POINT({})", render_coordinate([longitude, latitude]))
            }
            Self::LineString(vertices) => render_line(&vertices),
            Self::PointAndLine { point, line } => format!(
                "GEOMETRYCOLLECTION(POINT({}), {})",
                render_coordinate(point),
                render_line(&line)
            ),
            Self::Polygon(rings) => {
                let ring = |ring: &Vec<_>| render_vertices(ring.iter().chain(ring.first()));
                let rings: Vec<_> = rings.iter().map(ring).collect();
                format!("POLYGON({})", rings.join(", "))
            }
        }
    }
}

fn render_coordinate(point: [f64; 2]) -> String {
    let [x, y, z] = vector(point);
    let longitude = y.atan2(x).to_degrees();
    let latitude = z.atan2((x * x + y * y).sqrt()).to_degrees();
    let coordinate = |value| format_g(if value == 0.0 { 0.0 } else { value }, 15, false, false);
    format!("{} {}", coordinate(longitude), coordinate(latitude))
}

fn render_line(vertices: &[[f64; 2]]) -> String {
    format!("LINESTRING{}", render_vertices(vertices))
}

fn render_vertices<'a>(vertices: impl IntoIterator<Item = &'a [f64; 2]>) -> String {
    let vertices = vertices
        .into_iter()
        .map(|vertex| render_coordinate(*vertex));
    format!("({})", vertices.collect::<Vec<_>>().join(", "))
}

#[cfg(test)]
mod tests {
    use super::{Geography, from_text};

    #[test]
    fn line_and_collection_guards_reject_unimplemented_spherical_topology() {
        for text in [
            "LINESTRING(0 0,10 0,5 0)",
            "LINESTRING(0 0,1 1,0 1,1 0)",
            "GEOMETRYCOLLECTION(POINT(8 9),POINT(1 2),LINESTRING(3 4,5 6))",
            "GEOMETRYCOLLECTION(POINT(5 0),LINESTRING(0 0,10 0))",
            "GEOMETRYCOLLECTION(LINESTRING(0 0,1 1),LINESTRING(2 2,3 3))",
        ] {
            assert!(
                matches!(from_text(text, false), Err(super::Error::Unsupported)),
                "{text}"
            );
        }
        let nested = format!(
            "{}POINT(1 2){}",
            "GEOMETRYCOLLECTION(".repeat(66),
            ")".repeat(66)
        );
        assert!(matches!(
            from_text(&nested, false),
            Err(super::Error::Unsupported)
        ));
    }

    #[test]
    fn a_polygon_in_a_collection_is_unsupported_before_its_orientation_is_checked() {
        for text in [
            "GEOMETRYCOLLECTION(POLYGON((0 0,4 0,4 4,0 4,0 0),(1 1,2 1,2 2,1 2,1 1)))",
            "GEOMETRYCOLLECTION(POLYGON((0 0,4 0,4 4,0 4,0 0),(1 1,2 1,2 2,1 2,1 1)),POLYGON((10 10,11 10,10 11,10 10)))",
            "GEOMETRYCOLLECTION(GEOMETRYCOLLECTION(POLYGON((0 0,4 0,4 4,0 4,0 0),(1 1,2 1,2 2,1 2,1 1))))",
        ] {
            assert!(
                matches!(from_text(text, true), Err(super::Error::Unsupported)),
                "{text}"
            );
        }
    }

    #[test]
    fn wkt_whitespace_is_absl_ascii_isspace_including_the_vertical_tab() {
        for text in [
            "POINT(1\u{b}2)",
            "\u{b}POINT(1 2)",
            "POINT(1 2)\u{b}",
            "POINT\u{b}(1 2)",
            "POINT(\u{b}1 2\u{b})",
            "POINT(1\u{c}2)",
        ] {
            assert_eq!(
                from_text(text, false)
                    .map(Geography::to_text)
                    .ok()
                    .as_deref(),
                Some("POINT(1 2)"),
                "real_bigquery executions 2026-10-14 of `SELECT ST_ASTEXT(ST_GEOGFROMTEXT(...))` \
                 against bigquerytest-503519 read {text:?} as POINT(1 2)",
            );
        }
        assert_eq!(
            from_text("POINT\u{b}EMPTY", false)
                .map(Geography::to_text)
                .ok()
                .as_deref(),
            Some("GEOMETRYCOLLECTION EMPTY"),
        );
    }
}
