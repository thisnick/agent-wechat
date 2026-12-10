import test from "node:test";
import assert from "node:assert/strict";
import {
  formatContactAddedDate,
  formatContactRegion,
  MAX_CONTACT_LABEL_UTF16,
  parseCreatedLabelResult,
  sameLabelIds,
  validateContactLabelName,
} from "../src/contact-label-helpers.ts";

test("validateContactLabelName enforces 1..36 UTF-16 code units and rejects forbidden punctuation", () => {
  assert.deepEqual(validateContactLabelName("  Book Club "), { ok: true, value: "Book Club" });
  assert.deepEqual(validateContactLabelName("   "), { ok: false, code: "empty" });
  assert.deepEqual(validateContactLabelName("a".repeat(MAX_CONTACT_LABEL_UTF16)), { ok: true, value: "a".repeat(36) });
  assert.deepEqual(validateContactLabelName("a".repeat(MAX_CONTACT_LABEL_UTF16 + 1)), { ok: false, code: "too_long" });
  // Surrogate pair emojis count as 2 UTF-16 code units each.
  assert.deepEqual(validateContactLabelName("😀".repeat(18)), { ok: true, value: "😀".repeat(18) });
  assert.deepEqual(validateContactLabelName("😀".repeat(19)), { ok: false, code: "too_long" });
  for (const forbidden of ["a,b", "a;b", "a，b", "a；b", "a、b", "a\nb"]) {
    assert.deepEqual(validateContactLabelName(forbidden), { ok: false, code: "invalid_character" }, forbidden);
  }
});

test("sameLabelIds compares unordered ID sets", () => {
  assert.equal(sameLabelIds([1, 2], [2, 1]), true);
  assert.equal(sameLabelIds([1, 2], [1, 2, 3]), false);
  assert.equal(sameLabelIds([], []), true);
});

test("formatContactRegion and formatContactAddedDate omit empty or invalid values", () => {
  assert.equal(formatContactRegion({ country: "US", province: "California", city: "San Francisco" }), "San Francisco, California, US");
  assert.equal(formatContactRegion({ country: "CN", province: "Shanghai", city: null }), "Shanghai, CN");
  assert.equal(formatContactRegion({ country: null, province: null, city: null }), null);
  assert.equal(formatContactRegion(null), null);
  assert.ok(formatContactAddedDate("2023-11-14T22:13:20Z", "en-US"));
  assert.equal(formatContactAddedDate("not-a-date"), null);
  assert.equal(formatContactAddedDate(null), null);
});

test("parseCreatedLabelResult extracts nested label and reused flag", () => {
  assert.deepEqual(parseCreatedLabelResult({ label: { id: 7, name: "Work" }, reused: true }), { id: 7, name: "Work", reused: true });
  assert.deepEqual(parseCreatedLabelResult({ label: { id: 8, name: "Friends" } }), { id: 8, name: "Friends", reused: false });
  assert.equal(parseCreatedLabelResult(null), null);
  assert.equal(parseCreatedLabelResult({ label: { id: "bad", name: "x" } }), null);
});
