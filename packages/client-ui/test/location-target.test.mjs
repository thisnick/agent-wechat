import test from "node:test";
import assert from "node:assert/strict";
import { googleMapsCoordinateTarget, googleMapsLocationTarget } from "../src/location-target.ts";

test("location cards search supplied place text on the fixed Google Maps origin", () => {
  const target = new URL(googleMapsLocationTarget({ name: "Example & park", address: "Example street, Example city" }));
  assert.equal(target.origin, "https://www.google.com");
  assert.equal(target.pathname, "/maps/search/");
  assert.equal(target.searchParams.get("api"), "1");
  assert.equal(target.searchParams.get("query"), "Example & park, Example street, Example city");
  assert.equal(new URL(googleMapsLocationTarget({ name: "Example", address: "Example" })).searchParams.get("query"), "Example");
  assert.equal(new URL(googleMapsLocationTarget({ name: null, address: "示例街道" })).searchParams.get("query"), "示例街道");
});

test("map links carry WeChat's own numbers", () => {
  const location = { name: "Example park", address: null, latitude: 12.4, longitude: -45.2, wechatLatitude: 12.5, wechatLongitude: -45.25 };
  const search = new URL(googleMapsLocationTarget(location));
  assert.equal(search.searchParams.get("query"), "Example park near 12.5, -45.25");
  const pin = new URL(googleMapsCoordinateTarget(location));
  assert.equal(pin.origin, "https://www.google.com");
  assert.equal(pin.searchParams.get("api"), "1");
  assert.equal(pin.searchParams.get("query"), "12.5, -45.25");
  // An older daemon gives WeChat's numbers as the position.
  const older = new URL(googleMapsCoordinateTarget({ latitude: 12.5, longitude: -45.25 }));
  assert.equal(older.searchParams.get("query"), "12.5, -45.25");
  for (const [wechatLatitude, wechatLongitude] of [
    [NaN, 0],
    [0, Infinity],
    [91, 0],
    [0, -181],
  ])
    assert.equal(googleMapsCoordinateTarget({ wechatLatitude, wechatLongitude }), null);
});

test("coordinate-only and unusable place text do not invent a map coordinate conversion", () => {
  for (const location of [
    { name: null, address: null },
    { name: "  ", address: "" },
    { name: "bad\naddress", address: null },
    { name: "字".repeat(1000), address: null },
  ])
    assert.equal(googleMapsLocationTarget(location), null);
});
