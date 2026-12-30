//! The GeoJSON form of geographies. Its edges are straight on a map of longitudes and latitudes,
//! so lines get vertices in both directions.

use super::planar;
use super::shapes::{Degrees, Options, Shapes, check_place};
use super::sphere::polygon::Loop;
use super::sphere::{Edge, Point};
use super::{Error, Geography, Shape, degrees_text};
use crate::ascii::is_space;
use crate::encoding::double;

/// Parses one GeoJSON geometry as `ST_GEOGFROMGEOJSON` does.
///
/// # Errors
///
/// [`Error`] if the text is not JSON or not a geometry, or a shape in it does not pass the
/// checks of [`line`](super::line()) or [`polygon`](super::polygon).
pub fn from_geojson(text: &str) -> Result<Geography, Error> {
    let values = Parser {
        text: text.as_bytes(),
        at: 0,
    }
    .parse()?;
    let options = Options {
        planar: true,
        ..Options::default()
    };
    shapes(&values)?.union(options)
}

/// A JSON value. Those inside of it are positions in the list of all values.
enum Json {
    Null,
    Bool,
    Number(f64),
    Text(String),
    Array(Vec<usize>),
    Object(Vec<(String, usize)>),
}

/// A parser of the JSON that BigQuery takes here, which is a little more than JSON: names and
/// texts may stand in single quotes, a comma may follow the last member, and an element of an
/// array may be missing.
struct Parser<'a> {
    text: &'a [u8],
    at: usize,
}

impl Parser<'_> {
    /// All values of the text, the outermost one first.
    fn parse(mut self) -> Result<Vec<Json>, Error> {
        let mut values = Vec::new();
        // The arrays and objects that are not closed yet.
        let mut open: Vec<usize> = Vec::new();
        loop {
            let at = values.len();
            let value = self.value(matches!(
                open.last().map(|&outer| &values[outer]),
                Some(Json::Array(_))
            ))?;
            match open.last().map(|&outer| &mut values[outer]) {
                Some(Json::Array(elements)) => elements.push(at),
                Some(Json::Object(members)) => {
                    if let Some((_, value)) = members.last_mut() {
                        *value = at;
                    }
                }
                _ => {}
            }
            let mut has_begun = matches!(value, Json::Array(_) | Json::Object(_));
            values.push(value);
            if has_begun {
                open.push(at);
            }
            while let Some(&outer) = open.last() {
                let has_more = has_begun || self.is_comma(&values[outer])?;
                if has_more && self.is_member_next(&mut values[outer])? {
                    break;
                }
                has_begun = false;
                open.pop();
            }
            if open.is_empty() {
                return if self.peek().is_none() {
                    Ok(values)
                } else {
                    Err(self.error("Parser terminated before end of string"))
                };
            }
        }
    }

    /// The next byte that is not white space.
    fn peek(&mut self) -> Option<u8> {
        while self.text.get(self.at).is_some_and(|&byte| is_space(byte)) {
            self.at += 1;
        }
        self.text.get(self.at).copied()
    }

    /// An error with the text around the current position.
    fn error(&self, message: &str) -> Error {
        let around = self.at.saturating_sub(10)..self.text.len().min(self.at + 10);
        let around = String::from_utf8_lossy(&self.text[around]);
        Error(format!("{message}: {around}"))
    }

    /// The error for something else than what is `expected`, which BigQuery raises after it.
    fn unexpected(&mut self, expected: &str) -> Error {
        match self.peek() {
            None => self.error("Unexpected end of string"),
            Some(byte) if is_token(byte) => {
                self.at += 1;
                self.error(expected)
            }
            Some(_) => self.error("Unknown token type"),
        }
    }

    /// Reads a value, but of an array or object only the start.
    fn value(&mut self, is_element: bool) -> Result<Json, Error> {
        let Some(byte) = self.peek() else {
            return Err(self.error("Unexpected end of string"));
        };
        let rest = &self.text[self.at..];
        let (length, value) = match byte {
            b'[' => (1, Json::Array(Vec::new())),
            b'{' => (1, Json::Object(Vec::new())),
            b',' if is_element => (0, Json::Null),
            b'"' | b'\'' => return self.string(byte).map(Json::Text),
            b'-' | b'0'..=b'9' => return self.number().map(Json::Number),
            _ if rest.starts_with(b"null") => (4, Json::Null),
            _ if rest.starts_with(b"true") => (4, Json::Bool),
            _ if rest.starts_with(b"false") => (5, Json::Bool),
            _ if is_token(byte) => return Err(self.error("Unexpected token")),
            _ => return Err(self.error("Unknown token type")),
        };
        self.at += length;
        Ok(value)
    }

    /// After a value in `outer`: whether there is a comma. Otherwise that is where `outer` ends.
    fn is_comma(&mut self, outer: &Json) -> Result<bool, Error> {
        let (end, expected) = match outer {
            Json::Object(_) => (b'}', "Expected , or } after key:value pair"),
            _ => (b']', "Expected , or ] after array value"),
        };
        match self.peek() {
            Some(b',') => {
                self.at += 1;
                Ok(true)
            }
            Some(byte) if byte == end => Ok(false),
            _ => Err(self.unexpected(expected)),
        }
        .inspect(|&is_comma| self.at += usize::from(!is_comma))
    }

    /// Where a member of `outer` may start: whether there is one, whose name is then read.
    /// Otherwise that is where `outer` ends.
    fn is_member_next(&mut self, outer: &mut Json) -> Result<bool, Error> {
        let next = self.peek();
        let Json::Object(members) = outer else {
            let ends = next == Some(b']');
            self.at += usize::from(ends);
            return Ok(!ends);
        };
        match next {
            Some(b'}') => {
                self.at += 1;
                Ok(false)
            }
            Some(quote @ (b'"' | b'\'')) => {
                let name = self.string(quote)?;
                if self.peek() != Some(b':') {
                    return Err(self.error("Expected : between key:value pair"));
                }
                self.at += 1;
                members.push((name, 0));
                Ok(true)
            }
            None => Err(self.error("Unexpected end of string")),
            Some(_) => Err(self.error("Non-string key encountered while parsing object")),
        }
    }

    fn string(&mut self, quote: u8) -> Result<String, Error> {
        self.at += 1;
        let mut string = Vec::new();
        loop {
            let Some(&byte) = self.text.get(self.at) else {
                return Err(self.error("Closing quote expected in string"));
            };
            if byte == b'\\' {
                let Some((length, escaped)) = unescape(&self.text[self.at + 1..]) else {
                    return Err(self.error("Invalid escape sequence."));
                };
                self.at += 1 + length;
                string.extend(escaped.encode_utf8(&mut [0; 4]).as_bytes());
                continue;
            }
            self.at += 1;
            if byte == quote {
                return Ok(String::from_utf8_lossy(&string).into_owned());
            }
            string.push(byte);
        }
    }

    fn number(&mut self) -> Result<f64, Error> {
        let rest = &self.text[self.at..];
        let digits = |from: usize| {
            let digits = rest[from..].iter().take_while(|byte| byte.is_ascii_digit());
            from + digits.count()
        };
        let mut end = digits(usize::from(rest[0] == b'-'));
        if rest.get(end) == Some(&b'.') {
            end = digits(end + 1);
        }
        if let Some(b'e' | b'E') = rest.get(end) {
            let sign = usize::from(matches!(rest.get(end + 1), Some(b'+' | b'-')));
            let exponent = digits(end + 1 + sign);
            if exponent > end + 1 + sign {
                end = exponent;
            }
        }
        let number = std::str::from_utf8(&rest[..end]).ok();
        match number.and_then(double::parse) {
            Some(number) if number.is_finite() => {
                self.at += end;
                Ok(number)
            }
            _ => Err(self.error("Could not parse number")),
        }
    }
}

/// Whether a byte starts something that has a meaning in JSON, or a word.
fn is_token(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || b"_$\"'-{}[]:,".contains(&byte)
}

/// The character that the text after a backslash stands for, and the length of that text.
fn unescape(rest: &[u8]) -> Option<(usize, char)> {
    let hex = |digits: usize| {
        let digits = rest.get(1..=digits)?;
        let digits = std::str::from_utf8(digits).ok()?;
        let code = u32::from_str_radix(digits, 16).ok()?;
        Some((1 + digits.len(), char::from_u32(code)?))
    };
    match rest.first()? {
        b'u' => hex(4),
        b'x' => hex(2),
        b'b' => Some((1, '\u{8}')),
        b'f' => Some((1, '\u{c}')),
        b'n' => Some((1, '\n')),
        b'r' => Some((1, '\r')),
        b't' => Some((1, '\t')),
        b'v' => Some((1, '\u{b}')),
        &byte => byte.is_ascii().then_some((1, char::from(byte))),
    }
}

fn wrong<T>(message: impl Into<String>) -> Result<T, Error> {
    Err(Error(message.into()))
}

/// The shapes of the geometry that is the first of the values.
fn shapes(values: &[Json]) -> Result<Shapes, Error> {
    let mut shapes = Shapes::default();
    let mut geometries = vec![0];
    while let Some(geometry) = geometries.pop() {
        let members = match &values[geometry] {
            Json::Object(members) => &members[..],
            Json::Null => &[],
            _ => return wrong("Expected JSON object"),
        };
        let member = |name: &str| {
            let found = members.iter().rev().find(|(each, _)| each == name);
            found.map(|(_, value)| &values[*value])
        };
        let name = match member("type") {
            None => return wrong("GeoJson object should have 'type' member"),
            Some(Json::Text(name)) => name,
            Some(_) => return wrong("Member 'type' should be a string"),
        };
        let kind = name.to_ascii_lowercase();
        let list = match kind.as_str() {
            "point" | "multipoint" | "linestring" | "multilinestring" | "polygon"
            | "multipolygon" => "coordinates",
            "geometrycollection" => "geometries",
            "feature" | "featurecollection" => {
                return wrong(
                    "GeoJSON reader accepts Geometry objects, not Feature or FeatureCollection \
                     objects",
                );
            }
            _ => return wrong(format!("Unknown GeoJSON element '{name}'")),
        };
        let Some(elements) = member(list) else {
            return wrong(format!("Missing member '{list}'"));
        };
        if let Some((name, _)) = members
            .iter()
            .find(|(name, _)| name != "type" && name != list)
        {
            return wrong(format!("Unknown member '{name}'"));
        }
        let Json::Array(elements) = elements else {
            return wrong(format!("Member '{list}' should be an array"));
        };
        let coordinates = Coordinates { values };
        match kind.as_str() {
            "point" => shapes.points.push(coordinates.place(elements)?),
            "multipoint" => shapes.points.extend(coordinates.line(elements)?),
            "linestring" => shapes.add_line(coordinates.line(elements)?),
            "multilinestring" => {
                for line in coordinates.lines(elements)? {
                    shapes.add_line(line);
                }
            }
            "polygon" => shapes.add_polygon(coordinates.rings(elements)?),
            "multipolygon" => {
                for &polygon in elements {
                    let rings = coordinates.array(polygon, "Polygon")?;
                    shapes.add_polygon(coordinates.rings(rings)?);
                }
            }
            _ => geometries.extend(elements.iter().rev()),
        }
    }
    Ok(shapes)
}

/// Reads arrays of coordinates.
struct Coordinates<'a> {
    values: &'a [Json],
}

impl<'a> Coordinates<'a> {
    fn array(&self, value: usize, name: &str) -> Result<&'a [usize], Error> {
        match &self.values[value] {
            Json::Array(elements) => Ok(elements),
            _ => wrong(format!("{name} coordinates should be an array")),
        }
    }

    fn place(&self, elements: &[usize]) -> Result<Degrees, Error> {
        let expected = "Point coordinates should be an array with";
        let &[longitude, latitude] = elements else {
            return wrong(if elements.len() < 2 {
                format!("{expected} at least two elements")
            } else {
                format!("{expected} no more than two elements")
            });
        };
        let number = |value: usize, name: &str| match self.values[value] {
            Json::Number(number) => Ok(number),
            _ => wrong(format!("{name} should be a number")),
        };
        let place = [
            number(longitude, "Longitude")?,
            number(latitude, "Latitude")?,
        ];
        check_place(place, "")?;
        Ok(place)
    }

    fn line(&self, elements: &[usize]) -> Result<Vec<Degrees>, Error> {
        let places = elements.iter();
        places
            .map(|&place| self.place(self.array(place, "Point")?))
            .collect()
    }

    fn lines(&self, elements: &[usize]) -> Result<Vec<Vec<Degrees>>, Error> {
        let lines = elements.iter();
        lines
            .map(|&line| self.line(self.array(line, "Line")?))
            .collect()
    }

    fn rings(&self, elements: &[usize]) -> Result<Vec<Vec<Degrees>>, Error> {
        if elements.is_empty() {
            return wrong("Polygon should have shell");
        }
        self.lines(elements)
    }
}

/// The GeoJSON that `ST_ASGEOJSON` prints; `None` if a line or the polygon reaches the longitude
/// of 180 degrees.
pub(super) fn to_geojson(geography: &Geography) -> Option<String> {
    if geography.polygon.is_full() {
        return Some(FULL.to_owned());
    }
    // SHORTCUT: BigQuery cuts lines and polygons at this longitude. Doing the same needs the
    // edges of its cut, on which the first vertex of a ring and the last digits depend.
    if reaches_antimeridian(geography) {
        return None;
    }
    let [mut points, mut lines, mut polygons] = [const { Vec::new() }; 3];
    for shape in geography.shapes() {
        match shape {
            Shape::Point(point) => {
                points.push(place_text([point.longitude(), point.latitude()]));
            }
            Shape::Line(line) => lines.push(line_text(line)),
            Shape::Polygon(rings) => {
                let rings = rings.iter().map(|ring| {
                    let vertices: Vec<Point> = ring.closed_vertices().collect();
                    line_text(&vertices)
                });
                polygons.push(array_text(&rings.collect::<Vec<_>>()));
            }
        }
    }
    let geometries = [
        geometry("Point", &points),
        geometry("LineString", &lines),
        geometry("Polygon", &polygons),
    ];
    let geometries: Vec<String> = geometries.into_iter().flatten().collect();
    Some(match &geometries[..] {
        [geometry] => format!("{geometry} "),
        _ => format!(
            "{{ \"type\": \"GeometryCollection\", \"geometries\": {} }} ",
            array_text(&geometries)
        ),
    })
}

/// The whole sphere.
const FULL: &str = "{ \"type\": \"Polygon\", \"coordinates\": \
     [ [ [180, 90], [-180, 90], [-180, -90], [180, -90], [180, 90] ] ] } ";

/// Whether a line or the polygon has a place at the longitude of 180 degrees or at a pole.
fn reaches_antimeridian(geography: &Geography) -> bool {
    // More than the coordinates of a pole and of points at 180 degrees are off.
    const ERROR: f64 = 1e-15;

    let reaches = |[a, b]: Edge| {
        let [Point([ax, ay, _]), Point([bx, by, _])] = [a, b];
        let has_end = [[ax, ay], [bx, by]]
            .iter()
            .any(|[x, y]| *x <= ERROR && y.abs() <= ERROR);
        has_end || (ay > 0.0) != (by > 0.0) && (ax * by - bx * ay) / (by - ay) <= ERROR
    };
    let polygon = &geography.polygon;
    let mut lines = geography.lines.iter().flat_map(|line| line.windows(2));
    let mut rings = polygon.loops().iter().flat_map(Loop::oriented_edges);
    lines.any(|ends| reaches([ends[0], ends[1]]))
        || rings.any(reaches)
        || polygon.contains(Point([-1.0, 0.0, 0.0]))
}

/// One or more geometries of a kind.
fn geometry(kind: &str, coordinates: &[String]) -> Option<String> {
    let (multi, coordinates) = match coordinates {
        [] => return None,
        [single] => ("", single.clone()),
        _ => ("Multi", array_text(coordinates)),
    };
    Some(format!(
        "{{ \"type\": \"{multi}{kind}\", \"coordinates\": {coordinates} }}"
    ))
}

fn array_text(elements: &[String]) -> String {
    if elements.is_empty() {
        return "[ ]".to_owned();
    }
    format!("[ {} ]", elements.join(", "))
}

fn place_text([longitude, latitude]: Degrees) -> String {
    format!("[{}, {}]", degrees_text(longitude), degrees_text(latitude))
}

fn line_text(vertices: &[Point]) -> String {
    let places: Vec<String> = planar::to_map(vertices)
        .into_iter()
        .map(place_text)
        .collect();
    array_text(&places)
}
