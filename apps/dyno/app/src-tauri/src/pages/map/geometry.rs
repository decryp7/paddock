//! The world on a flat picture: the Equal Earth projection (Šavrič, Patterson and Jenny, 2018), with any longitude in the middle.

use super::world::{Country, Degrees};
use std::f64::consts::PI;

const A: [f64; 4] = [1.340_264, -0.081_106, 0.000_893, 0.003_796];
/// Half of the picture's width, before it is made 1.
const HALF: f64 = 2.0 * SQRT_3 * PI / (3.0 * A[0]);
const SQRT_3: f64 = 1.732_050_807_568_877_2;
/// Longer straight lines get points between, because the projection bends them. In degrees.
const STEP: f64 = 3.0;

/// A place on the picture. It goes from -1 to 1 from left to right, and from -[`tall`] to [`tall`] from top to bottom.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Place {
    pub x: f64,
    pub y: f64,
}

/// The same direction as an angle from -180 up to 180.
fn wrap(degrees: f64) -> f64 {
    (degrees + 180.0).rem_euclid(360.0) - 180.0
}

/// `from_middle`: degrees of longitude from the middle of the picture, -180 to 180.
fn project(from_middle: f64, lat: f64) -> Place {
    let t = (SQRT_3 / 2.0 * lat.to_radians().sin()).asin();
    let t2 = t * t;
    let t6 = t2 * t2 * t2;
    let across = 2.0 * SQRT_3 * from_middle.to_radians() * t.cos();
    Place {
        x: across / (3.0 * (9.0 * A[3] * t6 * t2 + 7.0 * A[2] * t6 + 3.0 * A[1] * t2 + A[0])) / HALF,
        y: -t * (A[3] * t6 * t2 + A[2] * t6 + A[1] * t2 + A[0]) / HALF,
    }
}

/// Where the poles are.
pub(super) fn tall() -> f64 {
    project(0.0, -90.0).y
}

/// Where a point of the earth is when this longitude is in the middle.
pub(super) fn place((lon, lat): Degrees, middle: f64) -> Place {
    project(wrap(lon - middle), lat)
}

/// The edge of the picture: the meridian that is half a turn away, at both sides.
pub(super) fn edge() -> Vec<Place> {
    bent(&[(180.0, 90.0), (180.0, -90.0), (-180.0, -90.0), (-180.0, 90.0)])
}

/// The outline of a country as closed lines. What goes over the edge is cut there and goes on at the other side.
pub(super) fn outline(of: &Country, middle: f64) -> Vec<Vec<Place>> {
    let around = [-360.0, 0.0, 360.0];
    let whole: Vec<_> = of.rings.iter().map(|ring| unrolled(ring, middle)).collect();
    let parts = whole.iter().flat_map(|ring| around.map(|turn| cut(ring, turn)));
    parts.filter(|part| part.len() > 2).map(|part| bent(&part)).collect()
}

/// The ring without jumps: longitudes are from the middle of the picture, and may go past the edge.
fn unrolled(ring: &[Degrees], middle: f64) -> Vec<Degrees> {
    let mut line: Vec<Degrees> = Vec::with_capacity(ring.len() + 3);
    for (lon, lat) in ring {
        let last = line.last().map_or(0.0, |p| p.0);
        line.push((last + wrap(lon - middle - last), *lat));
    }
    let (Some(first), Some(last)) = (line.first().copied(), line.last().copied()) else {
        return line;
    };
    // A ring around a pole ends a whole turn away from where it began. Its inside goes on to the pole.
    let back = last.0 + wrap(first.0 - last.0);
    if (back - first.0).abs() > 180.0 {
        let pole = 90.0_f64.copysign(first.1);
        line.extend([(back, first.1), (back, pole), (first.0, pole)]);
    }
    line
}

/// What of the ring lies in the picture when it is moved by `turn` degrees.
fn cut(ring: &[Degrees], turn: f64) -> Vec<Degrees> {
    let moved: Vec<_> = ring.iter().map(|(lon, lat)| (lon + turn, *lat)).collect();
    half(&half(&moved, -180.0, |lon| lon >= -180.0), 180.0, |lon| lon <= 180.0)
}

/// The part of a closed line at one side of a meridian (Sutherland and Hodgman).
fn half(line: &[Degrees], at: f64, keeps: fn(f64) -> bool) -> Vec<Degrees> {
    let mut kept = Vec::new();
    for (i, to) in line.iter().enumerate() {
        let from = line[(i + line.len() - 1) % line.len()];
        if keeps(from.0) != keeps(to.0) {
            let part = (at - from.0) / (to.0 - from.0);
            kept.push((at, from.1 + (to.1 - from.1) * part));
        }
        if keeps(to.0) {
            kept.push(*to);
        }
    }
    kept
}

/// The closed line on the picture, with points between those that are far from each other.
fn bent(line: &[Degrees]) -> Vec<Place> {
    let mut places = Vec::with_capacity(line.len());
    for (i, from) in line.iter().enumerate() {
        let to = line[(i + 1) % line.len()];
        let (x, y) = (to.0 - from.0, to.1 - from.1);
        let steps = (x.abs().max(y.abs()) / STEP).ceil().max(1.0) as u32;
        places.extend((0..steps).map(|step| {
            let part = f64::from(step) / f64::from(steps);
            project(from.0 + x * part, from.1 + y * part)
        }));
    }
    places
}

/// Whether a place is inside a country's outline.
pub(super) fn is_inside(outline: &[Vec<Place>], at: Place) -> bool {
    let crosses = |line: &Vec<Place>| {
        let pairs = line.iter().zip(line.iter().cycle().skip(1));
        let left = |(a, b): &(&Place, &Place)| (a.y > at.y) != (b.y > at.y) && at.x < (b.x - a.x) * (at.y - a.y) / (b.y - a.y) + a.x;
        pairs.filter(left).count()
    };
    outline.iter().map(crosses).sum::<usize>() % 2 == 1
}

/// The shortest way over the earth. It is in two parts when it goes over the edge, and there is none from a place to itself.
pub(super) fn way(from: Degrees, to: Degrees, middle: f64) -> Vec<Vec<Place>> {
    const STEPS: u32 = 32;
    let vector = |(lon, lat): Degrees| {
        let (lon, lat) = (lon.to_radians(), lat.to_radians());
        [lat.cos() * lon.cos(), lat.cos() * lon.sin(), lat.sin()]
    };
    let (a, b) = (vector(from), vector(to));
    let angle = a.iter().zip(b).map(|(a, b)| a * b).sum::<f64>().clamp(-1.0, 1.0).acos();
    // Below that the two are the same to the cosine.
    if angle < 1e-6 {
        return Vec::new();
    }
    let mut parts: Vec<Vec<Place>> = vec![Vec::new()];
    for step in 0..=STEPS {
        let done = f64::from(step) / f64::from(STEPS);
        let (x, y) = (((1.0 - done) * angle).sin() / angle.sin(), (done * angle).sin() / angle.sin());
        let [i, j, k] = [0, 1, 2].map(|n| x * a[n] + y * b[n]);
        let at = place((j.atan2(i).to_degrees(), k.clamp(-1.0, 1.0).asin().to_degrees()), middle);
        let last = parts.last().and_then(|part| part.last());
        if last.is_some_and(|last| (last.x - at.x).abs() > 1.0) {
            parts.push(Vec::new());
        }
        if let Some(part) = parts.last_mut() {
            part.push(at);
        }
    }
    parts.retain(|part| part.len() > 1);
    parts
}
