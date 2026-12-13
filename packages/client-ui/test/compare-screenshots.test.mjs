import test from "node:test";
import assert from "node:assert/strict";
import { mkdtemp, readFile, readdir, writeFile, mkdir } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { PNG } from "pngjs";
import { compare, composite, cropArea, describeGroup, differingShare, fingerprint, groupDuplicates, NAME, summary } from "../scripts/compare-screenshots.mjs";

/** A PNG of `width`×`height` in one colour, with `rects` ({ x, y, width, height, color }) painted on it. */
function png(width, height, color = [250, 250, 250], rects = [], options = {}) {
  const image = new PNG({ width, height, ...options });
  for (let i = 0; i < width * height; i++) image.data.set([...color, 255], i * 4);
  for (const rect of rects) {
    for (let y = rect.y; y < rect.y + rect.height; y++)
      for (let x = rect.x; x < rect.x + rect.width; x++) image.data.set([...rect.color, 255], (y * width + x) * 4);
  }
  return PNG.sync.write(image, options);
}

async function folders(before, after) {
  const root = await mkdtemp(join(tmpdir(), "compare-screenshots-"));
  for (const [dir, files] of [
    ["before", before],
    ["after", after],
  ]) {
    await mkdir(join(root, dir));
    for (const [name, bytes] of Object.entries(files)) await writeFile(join(root, dir, `${name}.png`), bytes);
  }
  return { beforeDir: join(root, "before"), afterDir: join(root, "after"), outDir: join(root, "out") };
}

test("screenshot names are scene, viewport and an optional language", () => {
  for (const name of ["chat-list@desktop", "chat-list@desktop@zh-CN", "login-qr@compact@en"]) assert.match(name, NAME);
  for (const name of ["chat-list", "Chat@desktop", "chat-list@desktop@zh-CN@x", "../x@desktop", "a b@desktop"]) assert.doesNotMatch(name, NAME);
});

test("a run sorts screenshots into changed, added, removed and unchanged", async () => {
  const base = png(400, 300);
  const dirs = await folders(
    { "same@desktop": base, "edited@desktop": base, "gone@desktop": base, "recoded@desktop": base },
    {
      "same@desktop": base,
      "edited@desktop": png(400, 300, [250, 250, 250], [{ x: 300, y: 250, width: 20, height: 10, color: [20, 20, 20] }]),
      "new@desktop": base,
      // The same pixels in different PNG bytes are not a change.
      "recoded@desktop": png(400, 300, [250, 250, 250], [], { deflateLevel: 0 }),
      ignored: base,
    },
  );
  const report = await compare({ ...dirs, baseSha: "a".repeat(40), baseSource: "baseline", headSha: "b".repeat(40) });
  const status = Object.fromEntries(report.entries.map((entry) => [entry.name, entry.status]));
  assert.deepEqual(status, {
    "edited@desktop": "changed",
    "gone@desktop": "removed",
    "new@desktop": "added",
    "recoded@desktop": "unchanged",
    "same@desktop": "unchanged",
  });
  assert.deepEqual(report.counts, { changed: 1, added: 1, removed: 1, unchanged: 2 });
  const edited = report.entries.find((entry) => entry.name === "edited@desktop");
  assert.equal(edited.diffPixels, 200);
  assert.deepEqual(edited.box, { x: 300, y: 250, width: 20, height: 10 });
  // Grown to the smallest crop and kept inside the 400×300 image.
  assert.deepEqual(edited.crop, { x: 160, y: 160, width: 240, height: 140 });
  assert.deepEqual(await readdir(join(dirs.outDir, "before")), ["edited@desktop.png", "gone@desktop.png"]);
  assert.deepEqual(await readdir(join(dirs.outDir, "after")), ["edited@desktop.png", "new@desktop.png"]);
  assert.deepEqual(await readdir(join(dirs.outDir, "diff")), ["edited@desktop.png"]);
  const crop = PNG.sync.read(await readFile(join(dirs.outDir, "crop", "edited@desktop.png")));
  assert.deepEqual([crop.width, crop.height], [240 * 3 + 12 * 2, 140], "before, after and diff side by side");
  assert.deepEqual(edited.cropImage, { width: crop.width, height: crop.height });
  const written = JSON.parse(await readFile(join(dirs.outDir, "report.json"), "utf8"));
  assert.deepEqual(written, report);
  assert.equal(report.base.source, "baseline");
  assert.match(summary(report), /1 changed · 1 added · 1 removed · 2 unchanged, compared with `aaaaaaa` \(stored baseline\)/);
});

test("a screenshot that changes size is shown whole, side by side", async () => {
  const dirs = await folders({ "grown@narrow": png(100, 80) }, { "grown@narrow": png(100, 120) });
  const [entry] = (await compare(dirs)).entries;
  assert.equal(entry.status, "changed");
  assert.deepEqual(entry.resized, { from: { width: 100, height: 80 }, to: { width: 100, height: 120 } });
  assert.deepEqual(await readdir(join(dirs.outDir, "diff")), []);
  const crop = PNG.sync.read(await readFile(join(dirs.outDir, "crop", "grown@narrow.png")));
  assert.deepEqual([crop.width, crop.height], [100 + 12 + 100, 120]);
});

test("one changed pixel in a tall screenshot keeps a non-zero ratio", async () => {
  const dirs = await folders(
    { "tall@desktop": png(1280, 2000) },
    { "tall@desktop": png(1280, 2000, [250, 250, 250], [{ x: 5, y: 1900, width: 1, height: 1, color: [0, 0, 0] }]) },
  );
  const [entry] = (await compare(dirs)).entries;
  assert.equal(entry.diffPixels, 1);
  assert.ok(entry.ratio > 0 && entry.ratio < 1e-6, String(entry.ratio));
});

test("crops grow around the change and stay inside the image", () => {
  assert.deepEqual(cropArea({ x: 600, y: 400, width: 10, height: 10 }, 1280, 800), { x: 485, y: 335, width: 240, height: 140 });
  assert.deepEqual(cropArea({ x: 0, y: 0, width: 5, height: 5 }, 1280, 800), { x: 0, y: 0, width: 240, height: 140 });
  assert.deepEqual(cropArea({ x: 1270, y: 790, width: 10, height: 10 }, 1280, 800), { x: 1040, y: 660, width: 240, height: 140 });
  assert.deepEqual(cropArea({ x: 100, y: 50, width: 900, height: 300 }, 1280, 800), { x: 84, y: 34, width: 932, height: 332 });
  assert.deepEqual(cropArea({ x: 0, y: 0, width: 100, height: 100 }, 120, 90), { x: 0, y: 0, width: 120, height: 90 }, "never larger than the image");
});

test("wide crops stack vertically", () => {
  const image = PNG.sync.read(png(600, 50));
  const area = { x: 0, y: 0, width: 600, height: 50 };
  const out = composite(
    [
      { png: image, area },
      { png: image, area },
      { png: image, area },
    ],
    true,
  );
  assert.deepEqual([out.width, out.height], [600, 50 * 3 + 12 * 2]);
});

test("the fingerprint names the set of changes and nothing else", () => {
  const changed = { name: "a@desktop", status: "changed", before: "1", after: "2" };
  const added = { name: "b@desktop", status: "added", before: null, after: "3" };
  const removed = { name: "c@desktop", status: "removed", before: "4", after: null };
  const unchanged = { name: "d@desktop", status: "unchanged", before: "5", after: "5" };
  const print = fingerprint([changed, added, removed, unchanged]);
  assert.match(print, /^[0-9a-f]{64}$/);
  assert.equal(fingerprint([unchanged, removed, added, changed]), print, "order doesn't matter");
  assert.equal(fingerprint([changed, added, removed, { ...unchanged, after: "6", before: "6" }]), print, "unchanged screenshots don't count");
  assert.notEqual(fingerprint([{ ...changed, after: "9" }, added, removed]), print, "a different result is a different change");
  assert.equal(fingerprint([{ ...changed, before: "8" }, added, removed]), print, "the same result from a different base is the same change");
  assert.equal(fingerprint([unchanged]), "none");
});

test("new screenshots that look like another scene's are listed once per scene pair", async () => {
  const card = png(400, 300, [250, 250, 250], [{ x: 50, y: 50, width: 200, height: 120, color: [40, 90, 200] }]);
  const cardToggle = png(
    400,
    300,
    [250, 250, 250],
    [
      { x: 50, y: 50, width: 200, height: 120, color: [40, 90, 200] },
      { x: 300, y: 20, width: 10, height: 10, color: [200, 40, 40] },
    ],
  );
  const other = png(400, 300, [30, 30, 30]);
  const tooDifferent = png(
    400,
    300,
    [250, 250, 250],
    [
      { x: 50, y: 50, width: 200, height: 120, color: [40, 90, 200] },
      { x: 0, y: 200, width: 400, height: 4, color: [0, 0, 0] },
    ],
  );
  const dirs = await folders(
    { "details@desktop": card, "old-twin@desktop": card, "details@desktop@zh-CN": card },
    {
      "details@desktop": card,
      "old-twin@desktop": card, // already identical on the base: not listed again
      "details@desktop@zh-CN": card, // the same scene in another language: never a duplicate
      "retry@desktop": cardToggle, // new, 100 of 120000 pixels apart
      "retry@desktop@zh-CN": cardToggle,
      "cached@desktop": card, // new and identical
      "busy@desktop": tooDifferent, // 1600 pixels apart: over 1%
      "dark@desktop": other,
      "cached@narrow": png(200, 300), // another size
    },
  );
  const report = await compare(dirs);
  assert.deepEqual(
    report.duplicates.map((group) => [group.scene, group.like, group.shots.map((shot) => shot.name)]),
    [
      ["cached", "details", ["cached@desktop"]],
      ["cached", "old-twin", ["cached@desktop"]],
      ["cached", "retry", ["cached@desktop"]],
      ["retry", "details", ["retry@desktop", "retry@desktop@zh-CN"]],
      ["retry", "old-twin", ["retry@desktop"]],
    ],
    "busy (over 1%), dark (different), cached@narrow (another size), old-twin~details (already close) and cross-language pairs are left out",
  );
  assert.equal(report.duplicates[3].shots[0].ratio, 100 / 120000);
  assert.match(summary(report), /Possible duplicates[^\n]*\n\n- `cached` looks like `details` at desktop \(identical\)/);
});

test("differing share stops early and counts only clear differences", () => {
  const a = PNG.sync.read(png(100, 100));
  const faint = PNG.sync.read(png(100, 100, [240, 240, 240]));
  const spotted = PNG.sync.read(png(100, 100, [250, 250, 250], [{ x: 0, y: 0, width: 10, height: 10, color: [0, 0, 0] }]));
  assert.equal(differingShare(a, faint), 0, "a shade within the tolerance is not a difference");
  assert.equal(differingShare(a, spotted), 0.01);
  assert.ok(differingShare(a, spotted, 0.005) > 0.005, "stops once over the limit");
});

test("duplicate groups are described per scene pair", () => {
  const groups = groupDuplicates([
    { name: "b@desktop", of: "a@desktop", ratio: 0.0012 },
    { name: "b@desktop@zh-CN", of: "a@desktop@zh-CN", ratio: 0.0003 },
    { name: "c@narrow", of: "a@narrow", ratio: 0 },
  ]);
  assert.deepEqual(
    groups.map((group) => `${group.scene}~${group.like}`),
    ["c~a", "b~a"],
  );
  assert.equal(describeGroup(groups[0]), "at narrow (identical)");
  assert.equal(describeGroup(groups[1]), "at desktop and desktop·zh-CN (0.03–0.12% of pixels differ)");
  assert.equal(
    describeGroup({
      shots: [
        { name: "x@desktop", ratio: 0.00821 },
        { name: "x@compact", ratio: 0.00824 },
      ],
    }),
    "at compact and desktop (0.82% of pixels differ)",
  );
});

test("invariants are aggregated into report.json and failures are printed in the CI summary", async () => {
  const base = png(200, 150);
  const dirs = await folders({ "moments-viewer-carousel@desktop": base }, { "moments-viewer-carousel@desktop": base });
  const invariantsDir = join(dirs.outDir, "..", "invariants");
  await mkdir(invariantsDir);
  await writeFile(
    join(invariantsDir, "moments-viewer-carousel@desktop.json"),
    JSON.stringify({
      name: "moments-viewer-carousel@desktop",
      scene: "moments-viewer-carousel",
      viewport: "desktop",
      language: "en",
      checks: [
        { rule: "no-horizontal-overflow", status: "passed" },
        { rule: "lightbox-layout", status: "failed", detail: "media center shifted +76.0px horizontally" },
      ],
    }),
  );
  await writeFile(
    join(invariantsDir, "channels-cover-failed@desktop.json"),
    JSON.stringify({
      name: "channels-cover-failed@desktop",
      scene: "channels-cover-failed",
      viewport: "desktop",
      language: "en",
      checks: [
        { rule: "no-horizontal-overflow", status: "passed" },
        { rule: "loaded-images", status: "skipped" },
      ],
    }),
  );

  const report = await compare({ ...dirs, invariantsDir });
  assert.equal(report.invariants.scenes, 2);
  assert.equal(report.invariants.total, 3);
  assert.equal(report.invariants.passed, 2);
  assert.equal(report.invariants.failed, 1);
  assert.equal(report.invariants.skipped, 1);
  assert.deepEqual(report.invariants.failures, [
    {
      name: "moments-viewer-carousel@desktop",
      scene: "moments-viewer-carousel",
      rule: "lightbox-layout",
      detail: "media center shifted +76.0px horizontally",
    },
  ]);
  const loadedRule = report.invariants.rules.find((r) => r.id === "loaded-images");
  assert.deepEqual(loadedRule.skippedScenes, ["channels-cover-failed"]);
  const text = summary(report);
  assert.match(text, /Invariants: 5 rules · 2 passed · 1 failed · 1 skipped across 2 scenes/);
  assert.match(text, /- FAIL `moments-viewer-carousel@desktop` \[`lightbox-layout`\]: media center shifted \+76\.0px horizontally/);

  // Missing or empty invariantsDir leaves report.invariants omitted.
  const emptyDir = join(dirs.outDir, "..", "empty-invariants");
  await mkdir(emptyDir);
  assert.equal((await compare({ ...dirs, invariantsDir: emptyDir })).invariants, undefined);
  assert.equal((await compare({ ...dirs, invariantsDir: join(dirs.outDir, "..", "missing-invariants") })).invariants, undefined);
});
