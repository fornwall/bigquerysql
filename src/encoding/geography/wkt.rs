//! The well-known text form of geographies.

use super::shapes::{Degrees, Shapes};
use super::sphere::Point;
use super::sphere::polygon::Loop;
use super::{Error, Geography, degrees_text};
use crate::ascii::is_space;
use crate::encoding::double;

/// Parses WKT in the dialect of `ST_GEOGFROMTEXT`, with keywords in any case.
///
/// If `oriented`, a polygon's inside is to the left of its rings; otherwise it is on the smaller
/// side of the first ring.
///
/// # Errors
///
/// [`Error`] if the text is malformed, or a shape in it does not pass the checks of
/// [`line`](super::line()) or [`polygon`](super::polygon).
pub fn from_text(text: &str, oriented: bool) -> Result<Geography, Error> {
    Reader { text, at: 0 }.shapes()?.union(oriented)
}

/// The kinds of shapes that have coordinates.
#[derive(Debug, Clone, Copy)]
enum Kind {
    Point,
    MultiPoint,
    LineString,
    MultiLineString,
    Polygon,
    MultiPolygon,
}

struct Reader<'a> {
    text: &'a str,
    at: usize,
}

impl<'a> Reader<'a> {
    fn shapes(&mut self) -> Result<Shapes, Error> {
        self.srid()?;
        let mut shapes = Shapes::default();
        let mut depth = 0_usize;
        loop {
            // A shape begins here.
            let start = self.token();
            let word = start.to_ascii_uppercase();
            let kind = match word.as_str() {
                "POINT" => Some(Kind::Point),
                "MULTIPOINT" => Some(Kind::MultiPoint),
                "LINESTRING" => Some(Kind::LineString),
                "MULTILINESTRING" => Some(Kind::MultiLineString),
                "POLYGON" => Some(Kind::Polygon),
                "MULTIPOLYGON" => Some(Kind::MultiPolygon),
                "GEOMETRYCOLLECTION" | "FULLGLOBE" => None,
                "" => {
                    let message = format!("Unexpected end of data at position {}.", self.at);
                    return Err(Error(message));
                }
                _ => {
                    let saw = escaped(start);
                    let message = format!("Unexpected '{saw}' at position {}.", self.at);
                    return Err(Error(message));
                }
            };
            self.at += start.len();
            if word == "FULLGLOBE" {
                shapes.is_full = true;
            } else if !self.is_empty_or_open()? {
                match kind {
                    Some(kind) => self.coordinates(kind, &mut shapes)?,
                    None => {
                        depth += 1;
                        continue;
                    }
                }
            }
            loop {
                if depth == 0 {
                    return if self.token().is_empty() {
                        Ok(shapes)
                    } else {
                        Err(self.expected("end of data"))
                    };
                }
                if !self.is_last()? {
                    break;
                }
                depth -= 1;
            }
        }
    }

    /// The `SRID=4326;` that can come first.
    fn srid(&mut self) -> Result<(), Error> {
        if !self.token().eq_ignore_ascii_case("SRID") {
            return Ok(());
        }
        self.at += "SRID".len();
        if !self.take("=") {
            return Err(self.expected("'='"));
        }
        let srid = self.token();
        if !srid.starts_with(|c: char| c.is_ascii_digit()) {
            return Err(self.expected("SRID value"));
        }
        self.at += srid.len();
        if srid.trim_start_matches('0') != "4326" {
            return Err(Error(format!(
                "Only SRID 4326 is supported, input has: {srid}"
            )));
        }
        if !self.take(";") {
            return Err(self.expected("semicolon"));
        }
        Ok(())
    }

    /// The next word, number or other character, without going past it.
    fn token(&mut self) -> &'a str {
        let bytes = self.text.as_bytes();
        while bytes.get(self.at).is_some_and(|&byte| is_space(byte)) {
            self.at += 1;
        }
        let rest = &self.text[self.at..];
        let is_in_number = |c: char| c.is_ascii_digit() || matches!(c, '+' | '-' | '.');
        let end = match rest.chars().next() {
            None => 0,
            Some(c) if c.is_ascii_alphabetic() => rest
                .find(|c: char| !c.is_ascii_alphabetic())
                .unwrap_or(rest.len()),
            Some(c) if is_in_number(c) => rest
                .find(|c: char| !is_in_number(c) && !matches!(c, 'e' | 'E'))
                .unwrap_or(rest.len()),
            Some(c) => c.len_utf8(),
        };
        &rest[..end]
    }

    fn take(&mut self, token: &str) -> bool {
        let is_next = self.token() == token;
        if is_next {
            self.at += token.len();
        }
        is_next
    }

    fn expected(&mut self, what: &str) -> Error {
        let token = self.token();
        let saw = if token.is_empty() {
            "end of data".to_owned()
        } else {
            format!("'{}'", escaped(token))
        };
        Error(format!(
            "Expected {what}, but saw {saw} at position {}.",
            self.at
        ))
    }

    /// Reads what follows the name of a shape: `EMPTY` or an opening parenthesis. Returns
    /// whether it is empty.
    fn is_empty_or_open(&mut self) -> Result<bool, Error> {
        let token = self.token();
        if token.eq_ignore_ascii_case("EMPTY") {
            self.at += token.len();
            return Ok(true);
        }
        if ["Z", "M", "ZM"]
            .iter()
            .any(|name| token.eq_ignore_ascii_case(name))
        {
            return Err(Error("Z and M extensions are not supported.".to_owned()));
        }
        if self.take("(") {
            return Ok(false);
        }
        Err(self.expected("'(' or EMPTY"))
    }

    /// Reads the comma before the next member of a list, or the parenthesis after the last one.
    fn is_last(&mut self) -> Result<bool, Error> {
        if self.take(",") {
            return Ok(false);
        }
        if self.take(")") {
            return Ok(true);
        }
        Err(self.expected("',' or ')'"))
    }

    /// Reads a list whose opening parenthesis has been read.
    fn list(
        &mut self,
        member: &mut dyn FnMut(&mut Self) -> Result<(), Error>,
    ) -> Result<(), Error> {
        loop {
            member(self)?;
            if self.is_last()? {
                return Ok(());
            }
        }
    }

    /// Reads a list of members that each are `EMPTY` or a list, and calls `member` after the
    /// opening parenthesis of the ones that are not empty with its position.
    fn lists(
        &mut self,
        member: &mut dyn FnMut(&mut Self, usize) -> Result<(), Error>,
    ) -> Result<(), Error> {
        self.list(&mut |reader| {
            reader.token();
            let position = reader.at;
            if reader.is_empty_or_open()? {
                return Ok(());
            }
            member(reader, position)
        })
    }

    fn coordinates(&mut self, kind: Kind, shapes: &mut Shapes) -> Result<(), Error> {
        let start = self.at - 1;
        match kind {
            Kind::Point => {
                shapes.points.push(self.vertex()?);
                if !self.take(")") {
                    return Err(self.expected("')'"));
                }
                Ok(())
            }
            Kind::MultiPoint => self.list(&mut |reader| {
                let token = reader.token();
                if token.eq_ignore_ascii_case("EMPTY") {
                    reader.at += token.len();
                    return Ok(());
                }
                let is_enclosed = reader.take("(");
                shapes.points.push(reader.vertex()?);
                if is_enclosed && !reader.take(")") {
                    return Err(reader.expected("')'"));
                }
                Ok(())
            }),
            Kind::LineString => {
                let vertices = self.vertices()?;
                shapes.lines.push((start, vertices));
                Ok(())
            }
            Kind::MultiLineString => self.lists(&mut |reader, position| {
                shapes.lines.push((position, reader.vertices()?));
                Ok(())
            }),
            Kind::Polygon => {
                shapes.polygons.push(self.rings()?);
                Ok(())
            }
            Kind::MultiPolygon => self.lists(&mut |reader, _| {
                shapes.polygons.push(reader.rings()?);
                Ok(())
            }),
        }
    }

    /// Reads the rings of a polygon, with the position of the first one.
    fn rings(&mut self) -> Result<(usize, Vec<Vec<Degrees>>), Error> {
        self.token();
        let position = self.at;
        let mut rings = Vec::new();
        self.list(&mut |reader| {
            rings.push(if reader.is_empty_or_open()? {
                Vec::new()
            } else {
                reader.vertices()?
            });
            Ok(())
        })?;
        Ok((position, rings))
    }

    fn vertices(&mut self) -> Result<Vec<Degrees>, Error> {
        let mut vertices = Vec::new();
        self.list(&mut |reader| {
            vertices.push(reader.vertex()?);
            Ok(())
        })?;
        Ok(vertices)
    }

    fn vertex(&mut self) -> Result<Degrees, Error> {
        Ok([self.number("longitude")?, self.number("latitude")?])
    }

    fn number(&mut self, name: &str) -> Result<f64, Error> {
        let token = self.token();
        if !token.starts_with(|c: char| c.is_ascii_digit() || matches!(c, '+' | '-' | '.')) {
            return Err(self.expected(name));
        }
        let position = self.at;
        let Some(value) = double::parse(token) else {
            return Err(Error(format!(
                "Couldn't convert '{token}' to a number at position {position}."
            )));
        };
        if value.is_infinite() {
            return Err(Error(format!(
                "'{token}' overflowed floating point number at position {position}."
            )));
        }
        self.at += token.len();
        Ok(value)
    }
}

/// A token of the input as errors show it. Of a character outside of ASCII they show the first
/// byte.
fn escaped(token: &str) -> String {
    match token.as_bytes() {
        [byte @ 0x80..=0xff, ..] => format!("\\{byte:o}"),
        [b'\n'] => "\\n".to_owned(),
        [b'"'] => "\\\"".to_owned(),
        [b'\''] => "\\'".to_owned(),
        [b'\\'] => "\\\\".to_owned(),
        [byte @ (0..0x20 | 0x7f)] => format!("\\{byte:03o}"),
        _ => token.to_owned(),
    }
}

/// The text of a geography.
pub(super) fn to_text(geography: &Geography) -> String {
    if geography.polygon.is_full() {
        // Two halves of the sphere.
        return "GEOMETRYCOLLECTION(POLYGON((0 0, 120 0, -120 0, 0 0)), \
                POLYGON((0 0, -120 0, 120 0, 0 0)))"
            .to_owned();
    }
    let mut parts = Vec::new();
    match geography.points[..] {
        [] => {}
        [point] => parts.push(format!("POINT({})", vertex_text(point))),
        _ => parts.push(format!(
            "MULTIPOINT{}",
            vertices_text(geography.points.iter().copied())
        )),
    }
    let lines = geography.lines.iter();
    let lines: Vec<String> = lines
        .map(|line| vertices_text(line.iter().copied()))
        .collect();
    parts.extend(of_kind("LINESTRING", &lines));
    let polygons: Vec<String> = geography
        .polygon
        .shells()
        .map(|rings| {
            let rings: Vec<String> = rings.iter().map(|ring| ring_text(ring)).collect();
            format!("({})", rings.join(", "))
        })
        .collect();
    parts.extend(of_kind("POLYGON", &polygons));
    match &parts[..] {
        [] => "GEOMETRYCOLLECTION EMPTY".to_owned(),
        [part] => part.clone(),
        _ => format!("GEOMETRYCOLLECTION({})", parts.join(", ")),
    }
}

fn of_kind(name: &str, shapes: &[String]) -> Option<String> {
    match shapes {
        [] => None,
        [shape] => Some(format!("{name}{shape}")),
        _ => Some(format!("MULTI{name}({})", shapes.join(", "))),
    }
}

fn ring_text(ring: &Loop) -> String {
    vertices_text(
        ring.oriented_vertices()
            .chain(ring.oriented_vertices().next()),
    )
}

fn vertices_text(vertices: impl Iterator<Item = Point>) -> String {
    let vertices: Vec<String> = vertices.map(vertex_text).collect();
    format!("({})", vertices.join(", "))
}

fn vertex_text(vertex: Point) -> String {
    format!(
        "{} {}",
        degrees_text(vertex.longitude()),
        degrees_text(vertex.latitude())
    )
}
