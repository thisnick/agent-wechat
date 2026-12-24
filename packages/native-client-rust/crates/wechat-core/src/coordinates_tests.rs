use super::*;

/// Metres between two close points.
fn metres(a: Point, b: Point) -> f64 {
    let north = (a.0 - b.0) * 111_320.0;
    let east = (a.1 - b.1) * 111_320.0 * a.0.to_radians().cos();
    north.hypot(east)
}

/// WGS-84 points and their GCJ-02 form from the tests of an independent
/// implementation, https://github.com/googollee/eviltransform.
const REFERENCE: [(Point, Point); 3] = [
    (
        (31.1774276, 121.5272106),
        (31.17530398364597, 121.531541859215),
    ),
    (
        (22.543847, 113.912316),
        (22.540796131694766, 113.9171764808363),
    ),
    (
        (39.911954, 116.377817),
        (39.91334545536069, 116.38404722455657),
    ),
];

#[test]
fn outside_reference_points_convert_both_ways() {
    for (wgs84, gcj02) in REFERENCE {
        assert!(metres(wgs84_to_wechat(wgs84), gcj02) < 0.2);
        assert!(metres(wechat_to_wgs84(gcj02), wgs84) < 0.2);
    }
}

#[test]
fn every_pin_reads_back_as_it_was_sent() {
    let (south, north, west, east) = BOUNDS;
    let steps = |from: f64, to: f64| {
        (0..)
            .map(move |i| from + f64::from(i) * 0.83)
            .take_while(move |v| *v <= to)
    };
    // A grid over the whole box, and points on both sides of the border.
    // The odd offsets keep them off the line itself, where rounding decides the side.
    let grid = steps(south, north).flat_map(|lat| steps(west, east).map(move |lon| (lat, lon)));
    let border = rings()
        .flat_map(|ring| outline(ring).step_by(24))
        .flat_map(|(lat, lon)| {
            [
                (0.00413, 0.00271),
                (-0.00413, -0.00271),
                (-0.00413, 0.00271),
                (0.00413, -0.00271),
            ]
            .map(|(north, east)| (lat + north, lon + east))
        });
    let (mut inside, mut outside, mut ambiguous) = (0, 0, 0);
    for point in grid.chain(border) {
        let sent = rounded(point);
        let read = wechat_to_wgs84(wgs84_to_wechat(sent));
        if in_mainland_china(sent) {
            inside += 1;
            assert!(metres(read, sent) < 0.5, "{sent:?} read as {read:?}");
        } else if read == sent {
            outside += 1;
        } else {
            // Just outside the border: the numbers also fit a point inside.
            ambiguous += 1;
            assert!(in_mainland_china(read) && metres(read, sent) < 1_500.0);
        }
    }
    let counts = (inside, outside, ambiguous);
    assert!(
        inside > 1_000 && outside > 1_000 && ambiguous > 0,
        "{counts:?}"
    );
}

#[test]
fn only_mainland_china_is_converted() {
    for (place, point) in [
        ("Shanghai", (31.241946, 121.49526)),
        ("Beijing", (39.9072, 116.3914)),
        ("Sanya", (18.2479, 109.5083)),
        ("Kashgar", (39.47, 75.99)),
        ("Lhasa", (29.655, 91.117)),
        ("Harbin", (45.75, 126.64)),
        ("Dandong", (40.124, 124.39)),
        ("Zhuhai", (22.2206, 113.5496)),
        ("Gulangyu", (24.446, 118.065)),
        ("Zhoushan", (30.016, 122.106)),
        ("Huangqi", (26.334, 119.882)),
    ] {
        let moved = metres(wgs84_to_wechat(point), point);
        assert!((50.0..1_000.0).contains(&moved), "{place}: {moved}");
    }
    for (place, point) in [
        ("Hong Kong", (22.281, 114.158)),
        ("Hong Kong airport", (22.308, 113.9185)),
        ("Macau", (22.1975, 113.5408)),
        ("Taipei", (25.033, 121.5654)),
        ("Matsu", (26.156, 119.936)),
        ("Dongyin", (26.367, 120.49)),
        ("Wuqiu", (24.989, 119.452)),
        ("Kinmen", (24.434, 118.317)),
        ("Sinuiju", (40.1, 124.398)),
        ("Seoul", (37.5665, 126.978)),
        ("Hanoi", (21.028, 105.834)),
        ("Vladivostok", (43.115, 131.885)),
        ("Ulaanbaatar", (47.918, 106.917)),
        ("Kathmandu", (27.717, 85.324)),
        ("San Francisco", (37.7749, -122.4194)),
        ("Sydney", (-33.8568, 151.2153)),
        ("North Pole", (90.0, 180.0)),
    ] {
        assert_eq!(wgs84_to_wechat(point), point, "{place}");
        assert_eq!(wechat_to_wgs84(point), point, "{place}");
    }
}

#[test]
fn the_outline_is_whole_and_inside_its_box() {
    let (south, north, west, east) = BOUNDS;
    let mut bytes = 0;
    for ring in rings() {
        assert!(ring.len() >= 3 * 8);
        bytes += 4 + ring.len();
        for (latitude, longitude) in outline(ring) {
            assert!((south..=north).contains(&latitude), "{latitude}");
            assert!((west..=east).contains(&longitude), "{longitude}");
        }
    }
    // A ring cut short or a stray byte would end the rings early.
    assert_eq!(bytes, MAINLAND_CHINA.len());
}
