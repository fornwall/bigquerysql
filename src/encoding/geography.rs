//! `GEOGRAPHY` values: points, lines and areas on the sphere, the normal form in which
//! BigQuery keeps them, and their text.

use super::double::format_g;

mod antimeridian;
mod geojson;
mod planar;
mod shapes;
pub mod sphere;
mod wkb;
mod wkt;

pub use geojson::from_geojson;
pub use shapes::{Options, SNAP_RADIUS, line, polygon, union};
pub use wkb::from_wkb;
pub use wkt::from_text;

use sphere::Point;
use sphere::limits::Unfinished;
use sphere::overlay::{Overlay, Region};
use sphere::polygon::{Loop, Polygon};
use wkb::from_wkb_hex;

/// A `GEOGRAPHY` value in its normal form: no point is on a line or in the polygon, lines meet
/// only at their vertices and do not enter the polygon, and vertices are not nearer to each other
/// than [`SNAP_RADIUS`].
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Geography {
    points: Vec<Point>,
    lines: Vec<Vec<Point>>,
    polygon: Polygon,
}

/// A part of a [`Geography`] that is connected, or touches itself.
#[derive(Clone, Debug)]
pub enum Shape<'a> {
    /// A point.
    Point(Point),
    /// A line of two or more vertices.
    Line(&'a [Point]),
    /// A loop, and the holes in it.
    Polygon(Vec<&'a Loop>),
}

/// Why input gives no [`Geography`], in BigQuery's words. A function puts its name in front.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Error(pub String);

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Error {}

impl From<Unfinished> for Error {
    fn from(unfinished: Unfinished) -> Error {
        Error(match unfinished {
            Unfinished::Exhausted => {
                "resources exhausted. Try simplifying the geometry.".to_owned()
            }
            Unfinished::Stopped => "stopped".to_owned(),
        })
    }
}

/// The point `ST_GEOGPOINT(longitude, latitude)` returns.
///
/// # Errors
///
/// [`Error`] when a coordinate is not finite, the latitude is outside `[-90, 90]` or the
/// longitude is too large to tell where it is.
pub fn point(longitude: f64, latitude: f64) -> Result<Geography, Error> {
    let hint = if longitude.abs() <= 90.0 {
        "; check if longitude and latitude arguments order is correct"
    } else {
        ""
    };
    shapes::point([longitude, latitude], hint).map(Geography::from)
}

/// The geography that `ST_GEOGFROM` and what loads a value read of a text, which is WKT, GeoJSON, or
/// WKB as hexadecimal digits. The `options` are for WKT and WKB: GeoJSON is always planar.
///
/// # Errors
///
/// [`Error`] as for the function of the format that the text looks like.
pub fn from_any_text(text: &str, options: Options) -> Result<Geography, Error> {
    let text = super::trim_ascii_space(text);
    if text.is_empty() {
        return Err(missing());
    }
    if text.starts_with('{') {
        return from_geojson(text, false);
    }
    // The order of the bytes is first. Fewer digits are no object.
    let is_wkb = (text.starts_with("00") || text.starts_with("01")) && text.len() > 4;
    if is_wkb && text.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        if text.len() % 2 == 1 {
            return Err(Error("Invalid hex encoding of WKB.".to_owned()));
        }
        return from_wkb_hex(text, options);
    }
    from_text(text, options)
}

/// The geography that `ST_GEOGFROM` reads of bytes, which are WKB.
///
/// # Errors
///
/// [`Error`] as for [`from_wkb`], or if the bytes do not start as WKB does.
pub fn from_any_bytes(bytes: &[u8]) -> Result<Geography, Error> {
    match bytes {
        [] => Err(missing()),
        [0 | 1, ..] => from_wkb(bytes, Options::default()),
        _ => Err(Error(
            "Failed to find geography format for the input".to_owned(),
        )),
    }
}

fn missing() -> Error {
    Error("Geography value is missing".to_owned())
}

impl From<Point> for Geography {
    fn from(point: Point) -> Geography {
        Geography::from_normal(vec![point], Vec::new(), Polygon::default())
    }
}

impl From<Overlay> for Geography {
    fn from(overlay: Overlay) -> Geography {
        Geography::from_normal(overlay.points, overlay.lines, overlay.polygon)
    }
}

impl Geography {
    /// The geography of parts that are in normal form already.
    pub fn from_normal(points: Vec<Point>, lines: Vec<Vec<Point>>, polygon: Polygon) -> Self {
        Geography {
            points,
            lines,
            polygon,
        }
    }

    /// The whole sphere.
    pub fn full() -> Geography {
        Geography::from_normal(Vec::new(), Vec::new(), Polygon::full())
    }

    /// The points that are not on a line or in the polygon.
    pub fn points(&self) -> &[Point] {
        &self.points
    }

    /// The lines outside of the polygon, each of two or more vertices.
    pub fn lines(&self) -> &[Vec<Point>] {
        &self.lines
    }

    /// The area, which can have several parts and holes.
    pub fn polygon(&self) -> &Polygon {
        &self.polygon
    }

    /// All shapes in the order of the text form: points, lines, polygons.
    pub fn shapes(&self) -> impl Iterator<Item = Shape<'_>> {
        let points = self.points.iter().map(|&point| Shape::Point(point));
        let lines = self.lines.iter().map(|line| Shape::Line(line));
        points
            .chain(lines)
            .chain(self.polygon.shells().map(Shape::Polygon))
    }

    /// If this is the whole sphere, the two halves of it that stand for it in formats without a
    /// form of their own for it.
    fn halves(&self) -> Option<[Geography; 2]> {
        self.polygon.is_full().then(|| {
            [[0.0, 120.0, -120.0], [0.0, -120.0, 120.0]].map(|longitudes| {
                let vertices = longitudes.map(|longitude| Point::from_degrees(longitude, 0.0));
                let half = Polygon::from_parts(vec![Loop::new(vertices.to_vec())]);
                Geography::from_normal(Vec::new(), Vec::new(), half)
            })
        })
    }

    /// Whether there is nothing in the geography.
    pub fn is_empty(&self) -> bool {
        self.points.is_empty() && self.lines.is_empty() && self.polygon.is_empty()
    }

    /// The geography in the form that is combined with others.
    pub fn region(&self) -> Region {
        Region::new(&self.points, &self.lines, self.polygon.clone())
    }

    /// The WKT that `ST_ASTEXT` prints, with coordinates in C's `%.15g` form.
    pub fn to_text(&self) -> String {
        wkt::to_text(self)
    }

    /// The GeoJSON that `ST_ASGEOJSON` prints, in which lines and polygons are cut at the longitude
    /// of 180 degrees; `None` if that goes through a corner at a pole, where it is not known.
    pub fn to_geojson(&self) -> Option<String> {
        geojson::to_geojson(self)
    }

    /// The WKB that `ST_ASBINARY` returns.
    pub fn to_wkb(&self) -> Vec<u8> {
        wkb::to_wkb(self)
    }
}

/// A number of degrees as it stands in the text forms.
fn degrees_text(degrees: f64) -> String {
    format_g(if degrees == 0.0 { 0.0 } else { degrees }, 15, false, false)
}

#[cfg(test)]
mod tests;
