#!/usr/bin/env node
// Compares two folders of scene screenshots (`<scene>@<viewport>[@<language>].png`)
// and writes what a reviewer needs to <out>:
//
//   report.json         every screenshot's status, changed pixels and changed area
//   before/<name>.png   the old image of each changed or removed screenshot
//   after/<name>.png    the new image of each changed or added screenshot
//   diff/<name>.png     the whole screenshot with changed pixels marked
//   crop/<name>.png     the changed area zoomed: before, after and diff together
//
// Identical files are unchanged without decoding. Otherwise pixelmatch compares the
// pixels, ignoring anti-aliasing, and a screenshot with no differing pixel is
// unchanged too. The report's fingerprint names the exact set of changes, so an
// approval can cover one set and lapse when it changes (scripts/ci/visual-approval.mjs).
//
// The report also lists possible duplicates: a new or changed screenshot that looks
// like another scene's at the same size, at most DUPLICATE_RATIO of its pixels apart.
// A pair that was already that close in the before folder isn't listed again. With an
// empty before folder (a main baseline) every close pair is listed.
//
// Usage: node scripts/compare-screenshots.mjs <before-dir> <after-dir> <out-dir>
//          [--base-sha SHA] [--base-source baseline|captured] [--head-sha SHA]
// CI runs it after capturing a pull request (.github/workflows/ui-screenshots.yml).
import { createHash } from "node:crypto";
import { appendFile, copyFile, mkdir, readdir, readFile, rm, writeFile } from "node:fs/promises";
import { join } from "node:path";
import { pathToFileURL } from "node:url";
import pixelmatch from "pixelmatch";
import { PNG } from "pngjs";
import { INVARIANT_RULES } from "../scenes/invariants.mjs";

/** A screenshot name: scene, viewport and an optional language. */
export const NAME = /^[a-z0-9]+(?:-[a-z0-9]+)*@[a-z]+(?:@[A-Za-z]{2,3}(?:-[A-Za-z0-9]{2,8})*)?$/;
/** Changed pixels, as in pixelmatch's diff output; darker-in-after pixels use the second colour. */
const DIFF_COLORS = [
  [230, 0, 0],
  [0, 90, 230],
];
/** Space around the changed area in a crop, and the smallest crop. */
const PADDING = 16;
const MIN_CROP = { width: 240, height: 140 };
/** A crop wider than this stacks before, after and diff vertically. */
const SIDE_BY_SIDE_MAX = 520;
const GAP = 12;
const GAP_COLOR = [208, 215, 222];
/** The largest share of differing pixels at which two scenes' screenshots count as possible duplicates. */
export const DUPLICATE_RATIO = 0.01;
/** A pixel differs when a channel differs by more than this. */
const CHANNEL_TOLERANCE = 16;
/** Thumbnails for the duplicate search: GRID × GRID blocks of mean luminance. */
const GRID = 32;
/** Decoded screenshots kept while checking pairs. */
const CACHE_SIZE = 48;

const sha256 = (bytes) => createHash("sha256").update(bytes).digest("hex");

/** Names of the screenshots in `dir`, or an empty list when it doesn't exist. */
async function names(dir) {
  const files = await readdir(dir).catch((error) => (error.code === "ENOENT" ? [] : Promise.reject(error)));
  return files
    .filter((file) => file.endsWith(".png"))
    .map((file) => file.slice(0, -4))
    .filter((name) => NAME.test(name));
}

/** The smallest box holding every changed pixel of a diff image, or null. */
export function changedBox(diff) {
  let minX = Infinity,
    minY = Infinity,
    maxX = -1,
    maxY = -1;
  const { width, height, data } = diff;
  for (let y = 0; y < height; y++) {
    for (let x = 0; x < width; x++) {
      const i = (y * width + x) * 4;
      if (DIFF_COLORS.some(([r, g, b]) => data[i] === r && data[i + 1] === g && data[i + 2] === b)) {
        if (x < minX) minX = x;
        if (x > maxX) maxX = x;
        if (y < minY) minY = y;
        if (y > maxY) maxY = y;
      }
    }
  }
  return maxX < 0 ? null : { x: minX, y: minY, width: maxX - minX + 1, height: maxY - minY + 1 };
}

/** `box` grown by PADDING and to at least MIN_CROP around its centre, kept inside the image. */
export function cropArea(box, width, height) {
  const grow = (start, size, min, limit) => {
    let a = start - PADDING;
    let b = start + size + PADDING;
    if (b - a < min) {
      const extra = min - (b - a);
      a -= Math.floor(extra / 2);
      b += Math.ceil(extra / 2);
    }
    if (a < 0) {
      b -= a;
      a = 0;
    }
    if (b > limit) {
      a -= b - limit;
      b = limit;
    }
    return [Math.max(0, a), Math.min(limit, b)];
  };
  const [x0, x1] = grow(box.x, box.width, MIN_CROP.width, width);
  const [y0, y1] = grow(box.y, box.height, MIN_CROP.height, height);
  return { x: x0, y: y0, width: x1 - x0, height: y1 - y0 };
}

/** A new white PNG. */
function canvas(width, height) {
  const png = new PNG({ width, height });
  png.data.fill(255);
  return png;
}

function fill(png, { x, y, width, height }, [r, g, b]) {
  for (let row = y; row < y + height; row++) {
    for (let col = x; col < x + width; col++) {
      const i = (row * png.width + col) * 4;
      png.data[i] = r;
      png.data[i + 1] = g;
      png.data[i + 2] = b;
      png.data[i + 3] = 255;
    }
  }
}

/** Places `parts` (each `{ png, area }`) in a row or a column, separated by gaps. */
export function composite(parts, vertical) {
  const sizes = parts.map(({ area }) => area);
  const width = vertical ? Math.max(...sizes.map((a) => a.width)) : sizes.reduce((sum, a) => sum + a.width, 0) + GAP * (parts.length - 1);
  const height = vertical ? sizes.reduce((sum, a) => sum + a.height, 0) + GAP * (parts.length - 1) : Math.max(...sizes.map((a) => a.height));
  const out = canvas(width, height);
  let offset = 0;
  parts.forEach(({ png, area }, index) => {
    if (index) {
      fill(out, vertical ? { x: 0, y: offset - GAP, width, height: GAP } : { x: offset - GAP, y: 0, width: GAP, height }, GAP_COLOR);
    }
    PNG.bitblt(png, out, area.x, area.y, area.width, area.height, vertical ? 0 : offset, vertical ? offset : 0);
    offset += (vertical ? area.height : area.width) + GAP;
  });
  return out;
}

/** Compares one pair of decoded images. Returns the counts, the changed area and the diff image. */
export function comparePair(before, after) {
  if (before.width !== after.width || before.height !== after.height) {
    const area = Math.max(before.width * before.height, after.width * after.height);
    return { diffPixels: area, ratio: 1, box: null, diff: null, resized: true };
  }
  const { width, height } = before;
  const diff = new PNG({ width, height });
  const diffPixels = pixelmatch(before.data, after.data, diff.data, width, height, {
    threshold: 0.1,
    includeAA: false,
    alpha: 0.25,
    diffColor: DIFF_COLORS[0],
    diffColorAlt: DIFF_COLORS[1],
  });
  return { diffPixels, ratio: diffPixels / (width * height), box: diffPixels ? changedBox(diff) : null, diff, resized: false };
}

/** The scene descriptions, by scene name, for the report. Missing when the scenes can't be loaded. */
async function sceneDescriptions() {
  try {
    const { scenes } = await import("../scenes/scenes.mjs");
    return new Map(
      scenes.map((scene) => [
        scene.name,
        String(scene.description ?? "")
          .replace(/\s+/g, " ")
          .trim(),
      ]),
    );
  } catch {
    return new Map();
  }
}

/** Mean luminance of each of GRID × GRID blocks. */
export function thumbnail(png) {
  const { width, height, data } = png;
  const sums = new Float64Array(GRID * GRID);
  const counts = new Uint32Array(GRID * GRID);
  for (let y = 0; y < height; y++) {
    const row = Math.min(GRID - 1, Math.floor((y * GRID) / height)) * GRID;
    for (let x = 0; x < width; x++) {
      const i = (y * width + x) * 4;
      const block = row + Math.min(GRID - 1, Math.floor((x * GRID) / width));
      sums[block] += 0.299 * data[i] + 0.587 * data[i + 1] + 0.114 * data[i + 2];
      counts[block] += 1;
    }
  }
  return Float32Array.from(sums, (sum, block) => (counts[block] ? sum / counts[block] : 0));
}

/**
 * The share of pixels that differ between two same-size images, or a value above
 * `limit` as soon as more than `limit` of them differ.
 */
export function differingShare(a, b, limit = 1) {
  const total = a.width * a.height;
  const allowed = Math.floor(limit * total);
  let count = 0;
  for (let i = 0; i < a.data.length; i += 4) {
    if (
      Math.abs(a.data[i] - b.data[i]) > CHANNEL_TOLERANCE ||
      Math.abs(a.data[i + 1] - b.data[i + 1]) > CHANNEL_TOLERANCE ||
      Math.abs(a.data[i + 2] - b.data[i + 2]) > CHANNEL_TOLERANCE ||
      Math.abs(a.data[i + 3] - b.data[i + 3]) > CHANNEL_TOLERANCE
    ) {
      count += 1;
      if (count > allowed) return count / total;
    }
  }
  return count / total;
}

/** Decodes the screenshots of `dir` on demand, keeping the most recent few. */
function decoder(dir) {
  const cache = new Map();
  return async (name) => {
    if (cache.has(name)) {
      const png = cache.get(name);
      cache.delete(name);
      cache.set(name, png);
      return png;
    }
    const png = PNG.sync.read(await readFile(join(dir, `${name}.png`)));
    cache.set(name, png);
    if (cache.size > CACHE_SIZE) cache.delete(cache.keys().next().value);
    return png;
  };
}

/**
 * Possible duplicates among the screenshots `names` in `dir`: pairs of different
 * scenes at the same viewport, language and size, at least one of them in `candidates`, whose pixels differ
 * in at most `ratio`. A pair already that close in `base` (`{ dir, names }`) is left
 * out. Each result is `{ name, of, ratio }`, closest first.
 */
export async function findDuplicates({ dir, names, candidates, base = null, ratio = DUPLICATE_RATIO }) {
  const read = decoder(dir);
  const info = new Map();
  for (const name of names) {
    const png = await read(name);
    const [scene, ...variant] = name.split("@");
    info.set(name, { scene, variant: variant.join("@"), width: png.width, height: png.height, thumb: thumbnail(png) });
  }
  // Pixels that don't count as differing differ by at most CHANNEL_TOLERANCE, so two
  // images within `ratio` have thumbnails at most this far apart on average.
  const bound = ratio * 255 + CHANNEL_TOLERANCE;
  const close = (a, b) => {
    let sum = 0;
    for (let i = 0; i < a.length; i++) sum += Math.abs(a[i] - b[i]);
    return sum / a.length <= bound;
  };
  const readBase = base ? decoder(base.dir) : null;
  const found = [];
  const seen = new Set();
  for (const name of [...candidates].sort()) {
    const a = info.get(name);
    if (!a) continue;
    for (const [other, b] of info) {
      // Only another scene at the same viewport, in the same language.
      if (b.scene === a.scene || b.variant !== a.variant || b.width !== a.width || b.height !== a.height) continue;
      const key = [name, other].sort().join("\n");
      if (seen.has(key) || !close(a.thumb, b.thumb)) continue;
      seen.add(key);
      const share = differingShare(await read(name), await read(other), ratio);
      if (share > ratio) continue;
      if (readBase && base.names.has(name) && base.names.has(other)) {
        const [oldA, oldB] = [await readBase(name), await readBase(other)];
        if (oldA.width === oldB.width && oldA.height === oldB.height && differingShare(oldA, oldB, ratio) <= ratio) continue;
      }
      found.push({ name, of: other, ratio: share });
    }
  }
  return found.sort((x, y) => x.ratio - y.ratio || x.name.localeCompare(y.name));
}

/**
 * Groups duplicate pairs by scene, since `coveredBy` applies to a whole scene:
 * `{ scene, like, shots: [{ name, of, ratio }] }`, closest first. `scene` is the
 * new or changed one.
 */
export function groupDuplicates(pairs) {
  const groups = new Map();
  for (const pair of pairs) {
    const scene = pair.name.split("@")[0];
    const like = pair.of.split("@")[0];
    const key = `${scene}\n${like}`;
    if (!groups.has(key)) groups.set(key, { scene, like, shots: [] });
    groups.get(key).shots.push(pair);
  }
  const closest = (group) => Math.min(...group.shots.map((shot) => shot.ratio));
  return [...groups.values()].sort((a, b) => closest(a) - closest(b) || a.scene.localeCompare(b.scene));
}

/** "desktop, compact and desktop·zh-CN (0.03–0.12% of pixels differ)" for a group. */
export function describeGroup(group) {
  const variants = group.shots.map((shot) => shot.name.split("@").slice(1).join("·")).sort();
  const where = variants.length > 1 ? `${variants.slice(0, -1).join(", ")} and ${variants.at(-1)}` : variants[0];
  const ratios = group.shots.map((shot) => shot.ratio);
  const pct = (value) => (value === 0 ? "0" : `${(value * 100).toFixed(2)}`);
  const [low, high] = [pct(Math.min(...ratios)), pct(Math.max(...ratios))];
  const how = high === "0" ? "identical" : `${low === high ? low : `${low}–${high}`}% of pixels differ`;
  return `at ${where} (${how})`;
}

/**
 * The fingerprint of a set of changes: a hash of each changed, added or removed
 * screenshot's name, status and resulting image. "none" when nothing changed.
 */
export function fingerprint(entries) {
  const changes = entries
    .filter((entry) => entry.status !== "unchanged")
    .map((entry) => `${entry.status} ${entry.name} ${entry.status === "removed" ? entry.before : entry.after}`)
    .sort();
  return changes.length ? sha256(changes.join("\n")) : "none";
}

/**
 * Aggregates per-shot `.json` files written by capture.spec.mjs under `invariantsDir`.
 * Returns `null` when no invariant files exist.
 */
export async function aggregateInvariants(invariantsDir) {
  if (!invariantsDir) return null;
  const files = await readdir(invariantsDir).catch((error) => (error.code === "ENOENT" ? [] : Promise.reject(error)));
  const jsonFiles = files.filter((file) => file.endsWith(".json")).sort();
  if (!jsonFiles.length) return null;

  const byRule = new Map(
    INVARIANT_RULES.map((rule) => [rule.id, { id: rule.id, scope: rule.scope, checked: 0, passed: 0, failed: 0, skipped: 0, skippedScenes: new Set() }]),
  );
  const scenes = new Set();
  const failures = [];
  let total = 0;
  let passed = 0;
  let failed = 0;
  let skipped = 0;

  for (const file of jsonFiles) {
    const record = JSON.parse(await readFile(join(invariantsDir, file), "utf8"));
    const entryName = typeof record?.name === "string" ? record.name : file.slice(0, -5);
    const sceneName = typeof record?.scene === "string" ? record.scene : entryName.split("@")[0];
    scenes.add(sceneName);
    for (const check of record?.checks ?? []) {
      const id = String(check?.rule ?? "");
      if (!id) continue;
      if (!byRule.has(id)) {
        byRule.set(id, { id, scope: id, checked: 0, passed: 0, failed: 0, skipped: 0, skippedScenes: new Set() });
      }
      const stat = byRule.get(id);
      if (check.status === "skipped") {
        stat.skipped += 1;
        stat.skippedScenes.add(sceneName);
        skipped += 1;
      } else if (check.status === "failed") {
        stat.checked += 1;
        stat.failed += 1;
        total += 1;
        failed += 1;
        failures.push({
          name: entryName,
          scene: sceneName,
          rule: id,
          detail: String(check.detail ?? "invariant failed"),
        });
      } else if (check.status === "passed") {
        stat.checked += 1;
        stat.passed += 1;
        total += 1;
        passed += 1;
      }
    }
  }

  const rules = [...byRule.values()].map((stat) => ({
    id: stat.id,
    scope: stat.scope,
    checked: stat.checked,
    passed: stat.passed,
    failed: stat.failed,
    skipped: stat.skipped,
    skippedScenes: [...stat.skippedScenes].sort(),
  }));

  return { scenes: scenes.size, total, passed, failed, skipped, rules, failures };
}

/** Compares `beforeDir` with `afterDir`, writes the review into `outDir` and returns the report. */
export async function compare({ beforeDir, afterDir, outDir, invariantsDir = null, baseSha = null, baseSource = null, headSha = null }) {
  await rm(outDir, { recursive: true, force: true });
  for (const sub of ["before", "after", "diff", "crop"]) await mkdir(join(outDir, sub), { recursive: true });
  const descriptions = await sceneDescriptions();
  const before = new Set(await names(beforeDir));
  const after = new Set(await names(afterDir));
  const entries = [];
  for (const name of [...new Set([...before, ...after])].sort()) {
    const scene = name.split("@")[0];
    const entry = { name, scene, description: descriptions.get(scene) ?? "", status: "unchanged", before: null, after: null };
    const oldBytes = before.has(name) ? await readFile(join(beforeDir, `${name}.png`)) : null;
    const newBytes = after.has(name) ? await readFile(join(afterDir, `${name}.png`)) : null;
    entry.before = oldBytes && sha256(oldBytes);
    entry.after = newBytes && sha256(newBytes);
    if (!oldBytes) {
      entry.status = "added";
      await copyFile(join(afterDir, `${name}.png`), join(outDir, "after", `${name}.png`));
    } else if (!newBytes) {
      entry.status = "removed";
      await copyFile(join(beforeDir, `${name}.png`), join(outDir, "before", `${name}.png`));
    } else if (entry.before !== entry.after) {
      const oldPng = PNG.sync.read(oldBytes);
      const newPng = PNG.sync.read(newBytes);
      const result = comparePair(oldPng, newPng);
      if (result.diffPixels > 0) {
        entry.status = "changed";
        entry.diffPixels = result.diffPixels;
        entry.ratio = result.ratio;
        entry.size = { width: newPng.width, height: newPng.height };
        await copyFile(join(beforeDir, `${name}.png`), join(outDir, "before", `${name}.png`));
        await copyFile(join(afterDir, `${name}.png`), join(outDir, "after", `${name}.png`));
        if (result.resized) {
          entry.resized = { from: { width: oldPng.width, height: oldPng.height }, to: entry.size };
          const parts = [oldPng, newPng].map((png) => ({ png, area: { x: 0, y: 0, width: png.width, height: png.height } }));
          const image = composite(parts, false);
          entry.cropImage = { width: image.width, height: image.height };
          await writeFile(join(outDir, "crop", `${name}.png`), PNG.sync.write(image));
        } else {
          entry.box = result.box;
          await writeFile(join(outDir, "diff", `${name}.png`), PNG.sync.write(result.diff));
          const area = cropArea(result.box, newPng.width, newPng.height);
          entry.crop = area;
          const parts = [oldPng, newPng, result.diff].map((png) => ({ png, area }));
          const image = composite(parts, area.width > SIDE_BY_SIDE_MAX);
          entry.cropImage = { width: image.width, height: image.height };
          await writeFile(join(outDir, "crop", `${name}.png`), PNG.sync.write(image));
        }
      }
    }
    entries.push(entry);
  }
  const count = (status) => entries.filter((entry) => entry.status === status).length;
  const current = entries.filter((entry) => entry.after).map((entry) => entry.name);
  const duplicates = groupDuplicates(
    await findDuplicates({
      dir: afterDir,
      names: current,
      candidates: entries.filter((entry) => entry.status === "added" || entry.status === "changed").map((entry) => entry.name),
      base: before.size ? { dir: beforeDir, names: before } : null,
    }),
  );
  const invariants = await aggregateInvariants(invariantsDir);
  const report = {
    version: 1,
    base: { sha: baseSha, source: baseSource },
    head: { sha: headSha },
    counts: { changed: count("changed"), added: count("added"), removed: count("removed"), unchanged: count("unchanged") },
    fingerprint: fingerprint(entries),
    entries,
    duplicates,
    ...(invariants ? { invariants } : {}),
  };
  await writeFile(join(outDir, "report.json"), `${JSON.stringify(report, null, 2)}\n`);
  return report;
}

/** A short Markdown summary of a report, for the job summary and CI log. */
export function summary(report) {
  const { changed, added, removed, unchanged } = report.counts;
  const lines = [
    "### UI screenshots",
    "",
    `${changed} changed · ${added} added · ${removed} removed · ${unchanged} unchanged` +
      (report.base.sha
        ? `, compared with \`${report.base.sha.slice(0, 7)}\` (${report.base.source === "captured" ? "captured in this run" : "stored baseline"})`
        : ""),
    "",
  ];
  if (report.invariants) {
    const inv = report.invariants;
    lines.push(`Invariants: ${inv.rules.length} rules · ${inv.passed} passed · ${inv.failed} failed · ${inv.skipped} skipped across ${inv.scenes} scenes`, "");
    for (const failure of inv.failures) {
      lines.push(`- FAIL \`${failure.name}\` [\`${failure.rule}\`]: ${failure.detail}`);
    }
    if (inv.failures.length) lines.push("");
  }
  for (const entry of report.entries.filter((e) => e.status !== "unchanged")) {
    lines.push(`- \`${entry.name}\` ${entry.status}${entry.status === "changed" ? `: ${entry.diffPixels} pixels (${(entry.ratio * 100).toFixed(2)}%)` : ""}`);
  }
  if (report.duplicates?.length) {
    lines.push("", "Possible duplicates (a scene that only checks behavior can use `coveredBy`):", "");
    for (const group of report.duplicates) lines.push(`- \`${group.scene}\` looks like \`${group.like}\` ${describeGroup(group)}`);
  }
  return `${lines.join("\n")}\n`;
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  const args = process.argv.slice(2);
  const option = (flag) => {
    const index = args.indexOf(flag);
    if (index < 0) return null;
    const [value] = args.splice(index, 2).slice(1);
    return value ?? null;
  };
  const baseSha = option("--base-sha");
  const baseSource = option("--base-source");
  const headSha = option("--head-sha");
  const invariantsDir = option("--invariants-dir");
  const [beforeDir, afterDir, outDir] = args;
  if (!beforeDir || !afterDir || !outDir) {
    console.error(
      "Usage: node scripts/compare-screenshots.mjs <before-dir> <after-dir> <out-dir> [--invariants-dir DIR] [--base-sha SHA] [--base-source baseline|captured] [--head-sha SHA]",
    );
    process.exit(2);
  }
  const report = await compare({ beforeDir, afterDir, outDir, invariantsDir, baseSha, baseSource, headSha });
  const text = summary(report);
  console.log(text);
  if (process.env.GITHUB_STEP_SUMMARY) await appendFile(process.env.GITHUB_STEP_SUMMARY, text);
}
