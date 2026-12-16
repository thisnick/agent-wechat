import assert from "node:assert/strict";
import test from "node:test";
import { NativeApiError } from "@agent-wechat/shared";
import { coverOffsetPercent, formatProfileRegion, halfWidthUnits, ownQrFilename, readableProfileError, utf8ByteLength } from "../src/me/profile-helpers.ts";

test("halfWidthUnits counts ASCII as 1 and CJK/emoji as 2", () => {
  assert.equal(halfWidthUnits("hello"), 5);
  assert.equal(halfWidthUnits("你好"), 4);
  assert.equal(halfWidthUnits("Hi 你好"), 7);
});

test("utf8ByteLength measures multi-byte UTF-8 accurately", () => {
  assert.equal(utf8ByteLength("hat"), 3);
  assert.equal(utf8ByteLength("小帽子"), 9);
});

test("formatProfileRegion joins non-empty parts cleanly", () => {
  assert.equal(formatProfileRegion({ country: "US", province: "California", city: "San Francisco" }), "US · California · San Francisco");
  assert.equal(formatProfileRegion({ country: "US", province: "", city: "Seattle" }), "US · Seattle");
  assert.equal(formatProfileRegion({ country: "", province: "", city: "" }), "");
});

test("coverOffsetPercent clamps offset into 0..100", () => {
  assert.equal(coverOffsetPercent(0), 50);
  assert.equal(coverOffsetPercent(-10000), 0);
  assert.equal(coverOffsetPercent(10000), 100);
  assert.equal(coverOffsetPercent(50000), 100);
});

test("ownQrFilename sanitizes account display name and picks extension", () => {
  assert.equal(ownQrFilename("Alex Morgan!", "image/png"), "wechat-qr-Alex-Morgan.png");
  assert.equal(ownQrFilename("   ", "image/jpeg"), "wechat-qr-me.jpg");
});

test("readableProfileError maps personal profile API error codes", () => {
  const err = new NativeApiError(400, "gender_cannot_be_cleared", "gender_cannot_be_cleared");
  assert.match(readableProfileError(err), /clearing gender/i);
  const imgErr = new NativeApiError(413, "image_size_limit", "image_size_limit");
  assert.match(readableProfileError(imgErr), /10 MiB/i);
});
