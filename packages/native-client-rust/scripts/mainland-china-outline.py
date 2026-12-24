#!/usr/bin/env python3
"""Build the outline of mainland China that decides where coordinates convert.

    curl -LO https://raw.githubusercontent.com/nvkelso/natural-earth-vector/ca96624a56bd078437bca8184e78163e5039ad19/geojson/ne_10m_admin_0_countries.geojson
    python3 -m venv venv && venv/bin/pip install shapely==2.1.2
    venv/bin/python packages/native-client-rust/scripts/mainland-china-outline.py ne_10m_admin_0_countries.geojson

It writes crates/wechat-core/src/data/mainland_china.bin, which
`crates/wechat-core/src/coordinates.rs` reads. Natural Earth is in the public
domain. Its Hong Kong, Macau and Taiwan are separate shapes and stay outside.

The outline is the land shape plus a strip of about 0.2 degrees of sea, so that
piers and small islands the source leaves out count too. The strip gives way
where another shape is nearer.

File format, little-endian: rings one after another, each a `u32` point count
followed by that many pairs of `i32` longitude and latitude in 1/100,000 degree.
A point is inside when a ray from it crosses the rings an odd number of times.
"""

import json
import struct
import sys
from pathlib import Path

from shapely.geometry import Point, box, shape
from shapely.ops import unary_union

SEA_DEGREES = 0.2
# Islands governed by Taiwan close to the mainland coast that the source leaves
# out: Wuqiu, and the Matsu Islands (Nangan, Beigan, Juguang and Dongyin).
ISLANDS = [(119.452, 24.989), (119.936, 26.156), (119.998, 26.224), (119.955, 25.965), (120.49, 26.367)]
ISLAND_DEGREES = 0.05
STEPS = 10
SIMPLIFY_DEGREES = 0.002
UNIT = 100_000
OUTPUT = Path(__file__).resolve().parents[1] / "crates/wechat-core/src/data/mainland_china.bin"


def outline(countries):
    shapes = {f["properties"]["ADM0_A3"]: shape(f["geometry"]).buffer(0) for f in countries["features"]}
    land = shapes.pop("CHN")
    near = land.buffer(0.8)
    others = [s.intersection(near) for s in shapes.values() if s.intersects(box(70, 0, 140, 57))]
    others = unary_union(others + [Point(island).buffer(ISLAND_DEGREES) for island in ISLANDS])
    area = land
    for step in range(1, STEPS + 1):
        reach = SEA_DEGREES * step / STEPS
        area = area.union(land.buffer(reach, quad_segs=4).difference(others.buffer(reach, quad_segs=4)))
    area = area.difference(others).buffer(0).simplify(SIMPLIFY_DEGREES)
    return getattr(area, "geoms", [area])


def main():
    countries = json.loads(Path(sys.argv[1]).read_text(encoding="utf-8"))
    data = bytearray()
    for polygon in outline(countries):
        for ring in [polygon.exterior, *polygon.interiors]:
            # The last point repeats the first one.
            points = list(ring.coords)[:-1]
            data += struct.pack("<I", len(points))
            for longitude, latitude in points:
                data += struct.pack("<ii", round(longitude * UNIT), round(latitude * UNIT))
    OUTPUT.write_bytes(data)
    print(f"{OUTPUT.name}: {len(data)} bytes")


if __name__ == "__main__":
    main()
