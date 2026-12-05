use super::{Error, cross, dot, parse_coordinate, same_point, vector};

pub(super) fn from_text(
    body: &str,
    oriented: bool,
    nested: bool,
) -> Result<Vec<Vec<[f64; 2]>>, Error> {
    if body.bytes().filter(|byte| *byte == b',').count() >= 4096 {
        return Err(Error::Unsupported);
    }
    let mut rings = Vec::new();
    let mut remaining = super::super::trim_ascii_space(body);
    loop {
        let ring = remaining.strip_prefix('(').ok_or(Error::Unsupported)?;
        let (coordinates, rest) = ring.split_once(')').ok_or(Error::Unsupported)?;
        let mut vertices = coordinates
            .split(',')
            .map(parse_coordinate)
            .collect::<Result<Vec<_>, _>>()?;
        vertices.dedup_by(|a, b| same_point(*a, *b));
        if vertices.len() < 4 || vertices.first() != vertices.last() {
            return Err(Error::Unsupported);
        }
        vertices.pop();
        rings.push(vertices);
        remaining = super::super::trim_ascii_space(rest);
        if remaining.is_empty() {
            break;
        }
        remaining =
            super::super::trim_ascii_space(remaining.strip_prefix(',').ok_or(Error::Unsupported)?);
    }
    normalize(&mut rings, oriented, nested)?;
    Ok(rings)
}

fn normalize(rings: &mut [Vec<[f64; 2]>], oriented: bool, nested: bool) -> Result<(), Error> {
    let sum = rings[0]
        .iter()
        .map(|point| vector(*point))
        .fold([0.0; 3], |mut sum, point| {
            for i in 0..3 {
                sum[i] += point[i];
            }
            sum
        });
    let center = unit(sum)?;
    let axis = if center[0].abs() < center[1].abs() {
        [1.0, 0.0, 0.0]
    } else {
        [0.0, 1.0, 0.0]
    };
    let x_axis = unit(cross(axis, center))?;
    let y_axis = cross(center, x_axis);
    let min_denominator = rings
        .iter()
        .flatten()
        .map(|point| dot(vector(*point), center))
        .fold(1.0, f64::min);
    if min_denominator <= 0.01 {
        return Err(Error::Unsupported);
    }
    let separation = 1e-12 / min_denominator.powi(2);
    let projected = rings
        .iter()
        .map(|ring| {
            ring.iter()
                .map(|point| {
                    let point = vector(*point);
                    let denominator = dot(point, center);
                    [
                        dot(point, x_axis) / denominator,
                        dot(point, y_axis) / denominator,
                    ]
                })
                .collect::<Vec<_>>()
        })
        .collect::<Vec<_>>();
    for (ring_index, ring) in projected.iter().enumerate() {
        for index in 0..ring.len() {
            let a = ring[index];
            let b = ring[(index + 1) % ring.len()];
            if (b[0] - a[0]).hypot(b[1] - a[1]) <= separation {
                return Err(Error::Unsupported);
            }
            orientation(a, b, ring[(index + 2) % ring.len()], separation)?;
            for other in index + 2..ring.len() {
                if index == 0 && other + 1 == ring.len() {
                    continue;
                }
                if !separated(
                    a,
                    b,
                    ring[other],
                    ring[(other + 1) % ring.len()],
                    separation,
                )? {
                    let loop_suffix = if rings.len() > 1 {
                        format!("; in loop {}", ring_index + 1)
                    } else {
                        String::new()
                    };
                    return Err(Error::Invalid(format!(
                        "ST_GeogFromText failed: Invalid polygon loop: Edge {index} crosses edge {other}{loop_suffix}"
                    )));
                }
            }
        }
    }
    for i in 1..projected.len() {
        for j in 0..i {
            let first = &projected[i];
            let second = &projected[j];
            for a in 0..first.len() {
                for b in 0..second.len() {
                    if !separated(
                        first[a],
                        first[(a + 1) % first.len()],
                        second[b],
                        second[(b + 1) % second.len()],
                        separation,
                    )? {
                        return Err(Error::Unsupported);
                    }
                }
            }
            if contains(second, first[0]) != (j == 0) || (j != 0 && contains(first, second[0])) {
                return Err(Error::Unsupported);
            }
        }
    }
    let has_holes = rings.len() > 1;
    for (i, (ring, points)) in rings.iter_mut().zip(&projected).enumerate() {
        let signed_area: f64 = (0..points.len())
            .map(|i| {
                let [x, y] = points[i];
                let [next_x, next_y] = points[(i + 1) % points.len()];
                x * next_y - y * next_x
            })
            .sum();
        if signed_area == 0.0 {
            return Err(Error::Unsupported);
        }
        if (signed_area > 0.0) != (i == 0) {
            if oriented {
                if has_holes {
                    return Err(if i == 0 || nested {
                        Error::Unsupported
                    } else {
                        Error::Invalid(
                            "ST_GeogFromText failed: Shape 0 has one or more edges with interior on the right.".to_owned(),
                        )
                    });
                }
            } else {
                ring.reverse();
            }
        }
    }
    Ok(())
}

fn unit(value: [f64; 3]) -> Result<[f64; 3], Error> {
    let length = dot(value, value).sqrt();
    if length < 1e-12 {
        return Err(Error::Unsupported);
    }
    Ok(value.map(|component| component / length))
}

fn orientation(a: [f64; 2], b: [f64; 2], c: [f64; 2], separation: f64) -> Result<bool, Error> {
    let left = (b[0] - a[0]) * (c[1] - a[1]);
    let right = (b[1] - a[1]) * (c[0] - a[0]);
    let scale = a
        .into_iter()
        .chain(b)
        .chain(c)
        .fold(f64::EPSILON, |scale, value| scale.max(value.abs()));
    let tolerance =
        separation * (b[0] - a[0]).hypot(b[1] - a[1]) + 64.0 * f64::EPSILON * scale * scale;
    if (left - right).abs() <= tolerance {
        return Err(Error::Unsupported);
    }
    Ok(left > right)
}

fn separated(
    a: [f64; 2],
    b: [f64; 2],
    c: [f64; 2],
    d: [f64; 2],
    separation: f64,
) -> Result<bool, Error> {
    for axis in 0..2 {
        let scale = a[axis]
            .abs()
            .max(b[axis].abs())
            .max(c[axis].abs())
            .max(d[axis].abs());
        let margin = separation + 64.0 * f64::EPSILON * scale;
        if a[axis].max(b[axis]) + margin < c[axis].min(d[axis])
            || c[axis].max(d[axis]) + margin < a[axis].min(b[axis])
        {
            return Ok(true);
        }
    }
    let first = orientation(a, b, c, separation)? == orientation(a, b, d, separation)?;
    let second = orientation(c, d, a, separation)? == orientation(c, d, b, separation)?;
    Ok(first || second)
}

fn contains(ring: &[[f64; 2]], point: [f64; 2]) -> bool {
    let mut inside = false;
    for i in 0..ring.len() {
        let a = ring[i];
        let b = ring[(i + 1) % ring.len()];
        if (a[1] > point[1]) != (b[1] > point[1])
            && point[0] < a[0] + (b[0] - a[0]) * (point[1] - a[1]) / (b[1] - a[1])
        {
            inside = !inside;
        }
    }
    inside
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn polygon_guards_refuse_unimplemented_or_ambiguous_topology() {
        for body in [
            "(0 0, 1 0, 0 1)",
            "(0 0, 1 0, 2 0, 0 0)",
            "(0 0, 1 0, 0 0)",
            "(0 0, 180 0, 0 1, 0 0)",
            "(0 0, 179.999 0, 89.9995 1, 0 0)",
            "(0 0, 120 0, -120 0, 0 0)",
            "(0 0, 1e-12 0, 0 1e-12, 0 0)",
            "(0 0, 1 0, 0 1, 0 0), (2 2, 3 2, 2 3, 2 2)",
            "(0 0, 4 0, 4 4, 0 4, 0 0), (0 0, 1 0, 0 1, 0 0)",
            "(0 0, 4 0, 4 4, 0 4, 0 0), (1 1, 3 1, 1 3, 1 1), (1.1 1.1, 2 1.1, 1.1 2, 1.1 1.1)",
        ] {
            assert!(
                matches!(from_text(body, false, false), Err(Error::Unsupported)),
                "{body}"
            );
        }
    }
}
