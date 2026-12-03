import test from "node:test";
import assert from "node:assert/strict";
import { compareContactLabels, mergeOmniHits } from "../src/contact-sort.ts";

test("compareContactLabels orders letters and CJK pinyin before non-letters with deterministic tie-breaks", () => {
  const rows = [
    { id: "u_star", name: "⭐ VIP" },
    { id: "u_num", name: "123 Support" },
    { id: "u_hash", name: "#general" },
    { id: "u_cyrillic", name: "Иван" },
    { id: "u_kana", name: "さくら" },
    { id: "u_z", name: "张伟" },
    { id: "u_c", name: "陈明" },
    { id: "u_e", name: "Élodie" },
    { id: "u_b2", name: "Bob" },
    { id: "u_b1", name: "bob" },
    { id: "u_a", name: "alice" },
    { id: "u_baobo", name: "鲍勃" },
  ];
  rows.sort((a, b) => compareContactLabels(a.name, b.name, a.id, b.id));
  const ids = rows.map((r) => r.id);

  // Chinese names sort by pinyin (鲍勃 < 陈明 < 张伟), not raw Unicode codepoint.
  assert.ok(ids.indexOf("u_baobo") < ids.indexOf("u_c"));
  assert.ok(ids.indexOf("u_c") < ids.indexOf("u_z"));
  // Latin names (including folded diacritics) sort case-insensitively with deterministic tie-break.
  assert.ok(ids.indexOf("u_a") < ids.indexOf("u_b1"));
  assert.ok(ids.indexOf("u_b1") < ids.indexOf("u_b2"));
  assert.ok(ids.indexOf("u_b2") < ids.indexOf("u_e"));
  // All Latin/Han names sort before digits, symbols, emoji, and non-Latin/non-Han scripts (# bucket).
  const firstHashBucket = Math.min(
    ids.indexOf("u_hash"),
    ids.indexOf("u_num"),
    ids.indexOf("u_star"),
    ids.indexOf("u_cyrillic"),
    ids.indexOf("u_kana"),
  );
  const lastLetter = Math.max(
    ids.indexOf("u_a"),
    ids.indexOf("u_e"),
    ids.indexOf("u_z"),
  );
  assert.ok(lastLetter < firstHashBucket);
});

test("compareContactLabels falls back to ID when labels are identical", () => {
  const rows = [
    { id: "wxid_b", name: "Alex" },
    { id: "wxid_a", name: "Alex" },
  ];
  rows.sort((a, b) => compareContactLabels(a.name, b.name, a.id, b.id));
  assert.deepEqual(
    rows.map((r) => r.id),
    ["wxid_a", "wxid_b"],
  );
});

test("mergeOmniHits preserves backend contact order and never drops peers when request state drifts", () => {
  const hits = [
    { id: "u_alice", name: "Alice", kind: "contacts" },
    { id: "u_bob", name: "Bob", kind: "contacts" },
    { id: "u_charlie", name: "Charlie", kind: "contacts" },
    { id: "u_drift", name: "Drifted", kind: "contacts" },
    { id: "u_stranger", name: "Stranger", kind: "otherPeople" },
  ];
  const requests = [
    { peerId: "u_bob", displayName: "Bob", isContact: true },
    { peerId: "u_drift", displayName: "Drifted", isContact: false },
    { peerId: "u_stranger", displayName: "Stranger", isContact: false },
    { peerId: "u_new", displayName: "New Person", isContact: false },
  ];
  const merged = mergeOmniHits(hits, requests, (r) => ({
    id: r.peerId,
    name: r.displayName,
    subtitle: r.isContact ? "Accepted" : "Pending",
    kind: r.isContact ? "contacts" : "otherPeople",
    request: r,
  }));

  // Saved contacts stay in backend order with Bob enriched in place.
  const contacts = merged.filter((h) => h.kind === "contacts");
  assert.deepEqual(
    contacts.map((h) => [h.id, h.subtitle ?? null]),
    [
      ["u_alice", null],
      ["u_bob", "Accepted"],
      ["u_charlie", null],
    ],
  );

  // Drifted peer moves cleanly to otherPeople instead of disappearing, and
  // u_stranger is deduplicated into one request-backed entry.
  const others = merged.filter((h) => h.kind === "otherPeople");
  assert.deepEqual(
    others.map((h) => h.id),
    ["u_drift", "u_stranger", "u_new"],
  );
});
