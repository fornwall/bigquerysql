//! `GEOGRAPHY` values: points, lines and areas on the sphere, the normal form in which
//! BigQuery keeps them, and their text.

use super::double::format_g;

mod shapes;
pub mod sphere;
mod wkt;

pub use shapes::{SNAP_RADIUS, line, polygon, union};
pub use wkt::from_text;

use sphere::Point;
use sphere::overlay::{Overlay, Region};
use sphere::polygon::Polygon;

/// A `GEOGRAPHY` value in its normal form: no point is on a line or in the polygon, lines meet
/// only at their vertices and do not enter the polygon, and vertices are not nearer to each other
/// than [`SNAP_RADIUS`].
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Geography {
    points: Vec<Point>,
    lines: Vec<Vec<Point>>,
    polygon: Polygon,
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

/// The point `ST_GEOGPOINT(longitude, latitude)` returns.
///
/// # Errors
///
/// [`Error`] when a coordinate is not finite, the latitude is outside `[-90, 90]` or the
/// longitude is too large to tell where it is.
pub fn point(longitude: f64, latitude: f64) -> Result<Geography, Error> {
    let hint = "; check if longitude and latitude arguments order is correct";
    shapes::point([longitude, latitude], hint).map(Geography::from)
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
}

/// A number of degrees as it stands in the text forms.
fn degrees_text(degrees: f64) -> String {
    format_g(if degrees == 0.0 { 0.0 } else { degrees }, 15, false, false)
}

#[cfg(test)]
mod tests;
