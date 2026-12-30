//! The well-known binary form of geographies.

use super::shapes::{Degrees, Options, Shapes};
use super::sphere::Point;
use super::{Error, Geography, Shape};

/// Set in the type of an object that is followed by its spatial reference system.
const HAS_SRID: u32 = 0x2000_0000;

/// The names of the types of objects, by their codes.
const NAMES: [&str; 26] = [
    "Geometry",
    "Point",
    "LineString",
    "Polygon",
    "MultiPoint",
    "MultiLineString",
    "MultiPolygon",
    "GeometryCollection",
    "CircularString",
    "CompoundCurve",
    "CurvePolygon",
    "MultiCurve",
    "MultiSurface",
    "Curve",
    "Surface",
    "PolyhedralSurface",
    "TIN",
    "Triangle",
    "Circle",
    "GeodesicString",
    "EllipticalCurve",
    "NurbsCurve",
    "Clothoid",
    "SpiralCurve",
    "CompoundSurface",
    "BrepSolid",
];

const POINT: u32 = 1;
const LINE: u32 = 2;
const POLYGON: u32 = 3;
const COLLECTION: u32 = 7;

/// Parses WKB as `ST_GEOGFROMWKB` does.
///
/// # Errors
///
/// [`Error`] if the bytes are malformed, or a shape in them does not pass the checks of
/// [`line`](super::line()) or [`polygon`](super::polygon).
pub fn from_wkb(bytes: &[u8], options: Options) -> Result<Geography, Error> {
    let mut reader = Reader {
        rest: bytes,
        is_little_endian: true,
    };
    let shapes = reader
        .shapes()
        .map_err(|Error(error)| Error(format!("{error}; during WKB parsing")))?;
    if !reader.rest.is_empty() {
        return Err(Error(
            "Extra bytes left in input after WKB parsing".to_owned(),
        ));
    }
    shapes
        .union(options)
        .map_err(|Error(error)| Error(format!("{error}; in WKB geography")))
}

/// Parses WKB that is written as hexadecimal digits. Of an odd number of them, the first one is a
/// byte of its own.
///
/// # Errors
///
/// [`Error`] as for [`from_wkb`], or if there is another character than a digit.
pub fn from_wkb_hex(text: &str, options: Options) -> Result<Geography, Error> {
    let mut bytes = Vec::with_capacity(text.len().div_ceil(2));
    let mut high = (text.len() % 2 == 1).then_some(0);
    for (at, character) in text.char_indices() {
        let Some(digit) = character.to_digit(16) else {
            return Err(Error(format!(
                "Failed to decode invalid hexadecimal string due to character at offset {at}: {text}"
            )));
        };
        let digit = digit as u8;
        match high.take() {
            Some(high) => bytes.push((high << 4) | digit),
            None => high = Some(digit),
        }
    }
    from_wkb(&bytes, options)
}

struct Reader<'a> {
    rest: &'a [u8],
    is_little_endian: bool,
}

impl Reader<'_> {
    fn shapes(&mut self) -> Result<Shapes, Error> {
        let mut shapes = Shapes::default();
        // The objects that are still to come, by the collection that they are in, and what they
        // have to be.
        let mut open: Vec<(u32, Option<u32>)> = vec![(1, None)];
        while let Some((left, expected)) = open.last_mut() {
            if *left == 0 {
                open.pop();
                continue;
            }
            *left -= 1;
            let expected = *expected;
            let kind = self.kind()?;
            if let Some(expected) = expected
                && kind != expected
            {
                return Err(Error(format!(
                    "Expected object of type '{}', but actual was '{}'",
                    NAMES[expected as usize], NAMES[kind as usize]
                )));
            }
            match kind {
                POINT => {
                    let place = [self.double("longitude")?, self.double("latitude")?];
                    // Without numbers it is the empty point.
                    if !place.iter().all(|degrees| degrees.is_nan()) {
                        shapes.points.push(place);
                    }
                }
                LINE => {
                    let line = self.places()?;
                    if !line.is_empty() {
                        shapes.add_line(line);
                    }
                }
                POLYGON => {
                    let rings = self.count("polygon rings")?;
                    if self.rest.len() / 4 < rings as usize {
                        return Err(Error("Inconsistent WKB polygon rings".to_owned()));
                    }
                    let rings = (0..rings).map(|_| self.places());
                    let rings: Vec<_> = rings.collect::<Result<_, _>>()?;
                    if !rings.is_empty() {
                        shapes.add_polygon(rings);
                    }
                }
                _ => {
                    let members = self.count("objects in collection")?;
                    open.push((members, (kind < COLLECTION).then(|| kind - 3)));
                }
            }
        }
        Ok(shapes)
    }

    /// Reads the start of an object: the order of its bytes and its type.
    fn kind(&mut self) -> Result<u32, Error> {
        self.is_little_endian = match self.take::<1>("byte order")? {
            [0] => false,
            [1] => true,
            [other] => return Err(Error(format!("Invalid WKB byte order '{other}'"))),
        };
        let written = self.integer("object type")?;
        let kind = written & !HAS_SRID;
        let has_srid = kind != written;
        let Some(name) = NAMES.get(kind as usize) else {
            let extended = if kind & 0xc000_0000 == 0 {
                ""
            } else {
                ", eWKB extensions M and Z not supported"
            };
            return Err(Error(format!("Unknown object type {written:#x}{extended}")));
        };
        if has_srid {
            let srid = self.integer("SRID")?;
            if srid != 4326 {
                return Err(Error(format!(
                    "Unsupported SRID {srid}, only SRID 4326 is supported"
                )));
            }
        }
        if !(POINT..=COLLECTION).contains(&kind) {
            return Err(Error(format!("Unsupported object type {name}")));
        }
        Ok(kind)
    }

    fn places(&mut self) -> Result<Vec<Degrees>, Error> {
        let places = self.count("line points")? as usize;
        if self.rest.len() / 16 < places {
            return Err(Error("Inconsistent WKB point list.".to_owned()));
        }
        (0..places)
            .map(|_| Ok([self.double("longitude")?, self.double("latitude")?]))
            .collect()
    }

    fn take<const N: usize>(&mut self, what: &str) -> Result<[u8; N], Error> {
        let Some((bytes, rest)) = self.rest.split_first_chunk() else {
            return Err(Error(format!("End of input while reading {what}")));
        };
        self.rest = rest;
        Ok(*bytes)
    }

    fn integer(&mut self, what: &str) -> Result<u32, Error> {
        let bytes = self.take(what)?;
        Ok(if self.is_little_endian {
            u32::from_le_bytes(bytes)
        } else {
            u32::from_be_bytes(bytes)
        })
    }

    fn count(&mut self, what: &str) -> Result<u32, Error> {
        self.integer(&format!("number of {what}"))
    }

    fn double(&mut self, what: &str) -> Result<f64, Error> {
        let bytes = self.take(what)?;
        Ok(if self.is_little_endian {
            f64::from_le_bytes(bytes)
        } else {
            f64::from_be_bytes(bytes)
        })
    }
}

/// The WKB that `ST_ASBINARY` returns.
pub(super) fn to_wkb(geography: &Geography) -> Vec<u8> {
    let halves = geography.halves();
    let shapes: Vec<Shape<'_>> = match &halves {
        Some(halves) => halves.iter().flat_map(Geography::shapes).collect(),
        None => geography.shapes().collect(),
    };
    let mut bytes = Vec::new();
    if let [shape] = &shapes[..] {
        write(shape, &mut bytes);
        return bytes;
    }
    let first = shapes.first().map(kind);
    let is_uniform = halves.is_none() && shapes.iter().all(|shape| Some(kind(shape)) == first);
    let collection = first
        .filter(|_| is_uniform)
        .map_or(COLLECTION, |kind| kind + 3);
    write_start(collection, &mut bytes);
    write_count(shapes.len(), &mut bytes);
    for shape in &shapes {
        write(shape, &mut bytes);
    }
    bytes
}

fn kind(shape: &Shape<'_>) -> u32 {
    match shape {
        Shape::Point(_) => POINT,
        Shape::Line(_) => LINE,
        Shape::Polygon(_) => POLYGON,
    }
}

fn write_start(kind: u32, bytes: &mut Vec<u8>) {
    bytes.push(1);
    bytes.extend(kind.to_le_bytes());
}

fn write_count(count: usize, bytes: &mut Vec<u8>) {
    bytes.extend((count as u32).to_le_bytes());
}

fn write(shape: &Shape<'_>, bytes: &mut Vec<u8>) {
    write_start(kind(shape), bytes);
    match shape {
        Shape::Point(point) => write_places(std::iter::once(*point), bytes),
        Shape::Line(vertices) => {
            write_count(vertices.len(), bytes);
            write_places(vertices.iter().copied(), bytes);
        }
        Shape::Polygon(rings) => {
            write_count(rings.len(), bytes);
            for ring in rings {
                write_count(ring.vertices().len() + 1, bytes);
                write_places(ring.closed_vertices(), bytes);
            }
        }
    }
}

fn write_places(points: impl Iterator<Item = Point>, bytes: &mut Vec<u8>) {
    for point in points {
        bytes.extend(point.longitude().to_le_bytes());
        bytes.extend(point.latitude().to_le_bytes());
    }
}
