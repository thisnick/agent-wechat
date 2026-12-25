//! Converting between WGS-84, which GPS and most tools use, and GCJ-02, which
//! WeChat's pins use in mainland China.
//!
//! GCJ-02 moves a point by 100 to 700 metres and is used only for mainland
//! China. Elsewhere, Hong Kong, Macau and Taiwan included, both systems give
//! the same numbers.
//!
//! The border comes from an outline of mainland China made of Natural Earth's
//! 1:10m land shape and a strip of sea; `packages/native-client-rust/scripts/mainland-china-outline.py`
//! builds it. It is right to 1 or 2 kilometres, so a point that close to a border can
//! be taken for the wrong side. A stored pin just outside the border can also
//! be the converted form of a point just inside, and is read as that one.

/// Latitude and longitude in degrees.
pub(crate) type Point = (f64, f64);

/// The outline's rings. Each is a `u32` point count followed by that many
/// `i32` pairs, longitude and latitude in 1/100,000 degree, little-endian.
static MAINLAND_CHINA: &[u8] = include_bytes!("data/mainland_china.bin");
/// Units of the outline in a degree.
const UNIT: f64 = 100_000.0;
/// A box around the outline: south, north, west and east.
const BOUNDS: (f64, f64, f64, f64) = (15.0, 54.0, 73.0, 136.0);

/// Semi-major axis and squared eccentricity of the ellipsoid GCJ-02 uses.
const AXIS: f64 = 6_378_245.0;
const ECCENTRICITY: f64 = 0.006_693_421_622_965_943;

/// The outline's rings, each as the bytes of its points.
fn rings() -> impl Iterator<Item = &'static [u8]> {
    let mut rest = MAINLAND_CHINA;
    std::iter::from_fn(move || {
        let (count, data) = rest.split_first_chunk::<4>()?;
        let bytes = usize::try_from(u32::from_le_bytes(*count)).ok()? * 8;
        let (ring, next) = data.split_at_checked(bytes)?;
        rest = next;
        Some(ring)
    })
}

/// The points of a ring, starting with its last one so that each neighbouring
/// pair is one edge.
fn outline(ring: &[u8]) -> impl Iterator<Item = Point> + '_ {
    let last = ring.len().saturating_sub(8);
    let points = ring[last..].chunks_exact(8).chain(ring.chunks_exact(8));
    points.map(|point| {
        let part = |at: usize| {
            let bytes = [point[at], point[at + 1], point[at + 2], point[at + 3]];
            f64::from(i32::from_le_bytes(bytes)) / UNIT
        };
        (part(4), part(0))
    })
}

/// Whether a point is in the box around the outline. The box is wide enough to
/// hold the GCJ-02 form of every point in the outline too.
fn in_bounds((latitude, longitude): Point) -> bool {
    let (south, north, west, east) = BOUNDS;
    (south..=north).contains(&latitude) && (west..=east).contains(&longitude)
}

/// Whether a WGS-84 point is in mainland China or the sea next to it.
fn in_mainland_china((latitude, longitude): Point) -> bool {
    if !in_bounds((latitude, longitude)) {
        return false;
    }
    let mut inside = false;
    for ring in rings() {
        let mut points = outline(ring);
        let Some(mut from) = points.next() else {
            continue;
        };
        for to in points {
            if (from.0 > latitude) != (to.0 > latitude)
                && longitude < (to.1 - from.1) * (latitude - from.0) / (to.0 - from.0) + from.1
            {
                inside = !inside;
            }
            from = to;
        }
    }
    inside
}

/// The GCJ-02 form of a WGS-84 point, as if it were in mainland China.
fn shifted((latitude, longitude): Point) -> Point {
    use std::f64::consts::PI;
    let (x, y) = (longitude - 105.0, latitude - 35.0);
    let wave = |amplitude: f64, turns: f64| amplitude * (turns * PI).sin();
    let common = wave(20.0, 6.0 * x) + wave(20.0, 2.0 * x);
    let north = -100.0
        + 2.0 * x
        + 3.0 * y
        + 0.2 * y * y
        + 0.1 * x * y
        + 0.2 * x.abs().sqrt()
        + (common + wave(20.0, y) + wave(40.0, y / 3.0)) * 2.0 / 3.0
        + (wave(160.0, y / 12.0) + wave(320.0, y / 30.0)) * 2.0 / 3.0;
    let east = 300.0
        + x
        + 2.0 * y
        + 0.1 * x * x
        + 0.1 * x * y
        + 0.1 * x.abs().sqrt()
        + (common + wave(20.0, x) + wave(40.0, x / 3.0)) * 2.0 / 3.0
        + (wave(150.0, x / 12.0) + wave(300.0, x / 30.0)) * 2.0 / 3.0;
    let radians = latitude.to_radians();
    let curve = 1.0 - ECCENTRICITY * radians.sin().powi(2);
    let north_radius = AXIS * (1.0 - ECCENTRICITY) / (curve * curve.sqrt());
    let east_radius = AXIS / curve.sqrt() * radians.cos();
    (
        latitude + (north / north_radius).to_degrees(),
        longitude + (east / east_radius).to_degrees(),
    )
}

/// The point whose shifted form is `target`. The shift changes little over its
/// own length, so each round removes nearly all of the remaining difference.
fn unshifted(target: Point) -> Point {
    let mut point = target;
    for _ in 0..12 {
        let reached = shifted(point);
        let off = (reached.0 - target.0, reached.1 - target.1);
        point = (point.0 - off.0, point.1 - off.1);
        if off.0.abs().max(off.1.abs()) < 1e-10 {
            break;
        }
    }
    point
}

/// Pins carry six decimals, about 0.1 metre.
fn rounded((latitude, longitude): Point) -> Point {
    let round = |degrees: f64| (degrees * 1e6).round() / 1e6;
    (round(latitude), round(longitude))
}

/// The numbers WeChat uses for a WGS-84 point. Outside mainland China they are
/// the same.
pub(crate) fn wgs84_to_wechat(point: Point) -> Point {
    if in_mainland_china(point) {
        rounded(shifted(point))
    } else {
        point
    }
}

/// The WGS-84 point WeChat's numbers stand for. Outside mainland China they are
/// the same.
pub(crate) fn wechat_to_wgs84(point: Point) -> Point {
    if !in_bounds(point) {
        return point;
    }
    let original = unshifted(point);
    if in_mainland_china(original) {
        rounded(original)
    } else {
        point
    }
}

#[cfg(test)]
#[path = "coordinates_tests.rs"]
mod tests;
