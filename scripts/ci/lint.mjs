// Runs Biome's linter over the TypeScript and JavaScript sources and fails when an area
// has more findings of a rule than lint.baseline.json records. See "Code health" in
// AGENTS.md. biome.json selects the rules.
//
// The baseline maps an area (a package, `scripts` or `docs`) to its count per rule, for
// the findings that existed when the rule was adopted. A rule that is not listed for an
// area allows none there, so every other rule is enforced in full. Counts are per area,
// not per file, so moving code between files of a package needs no baseline edit.
//
// A count may fall without the baseline changing, so a fix needs no baseline edit. The
// check then lists the counts that are below the baseline, because that slack would let
// the same number of new findings in. After fixing findings, or when an increase is
// agreed, run `pnpm lint --update` and commit the baseline; the pull request then shows
// the change for review.
//
//   pnpm lint            check the working tree
//   pnpm lint --update   rewrite the baseline from the working tree

import { spawnSync } from "node:child_process";
import { readFileSync, writeFileSync } from "node:fs";
import { resolve } from "node:path";
import { pathToFileURL } from "node:url";

const ROOT = resolve(import.meta.dirname, "../..");
const BASELINE = resolve(import.meta.dirname, "lint.baseline.json");
const BIOME = resolve(ROOT, "node_modules/.bin/biome");

/** The area a repository-relative path belongs to: `packages/<name>` or its first folder. */
export function areaOf(path) {
  const parts = path.split("/");
  return parts[0] === "packages" && parts.length > 2 ? `packages/${parts[1]}` : parts[0];
}

/**
 * Groups Biome's diagnostics as `{ area: { rule: [location, ...] } }`, where a location
 * is `path:line`. Diagnostics without a rule category or a path, such as a notice about
 * the configuration, are returned separately as text.
 */
export function group(diagnostics) {
  const findings = {};
  const other = [];
  for (const diagnostic of diagnostics) {
    const path = diagnostic.location?.path;
    const category = diagnostic.category ?? "";
    if (!path || !category.startsWith("lint/")) {
      other.push(`${category || "biome"}: ${diagnostic.message ?? ""}`.trim());
      continue;
    }
    const rule = category.slice("lint/".length);
    const line = diagnostic.location.start?.line;
    const area = areaOf(path);
    findings[area] ??= {};
    findings[area][rule] ??= [];
    findings[area][rule].push(line ? `${path}:${line}` : path);
  }
  return { findings, other };
}

/** The counts for grouped findings, with areas and rules sorted: `{ area: { rule: n } }`. */
export function countsOf(findings) {
  const sorted = (object) => Object.keys(object).sort();
  return Object.fromEntries(
    sorted(findings).map((area) => [area, Object.fromEntries(sorted(findings[area]).map((rule) => [rule, findings[area][rule].length]))]),
  );
}

/**
 * Compares grouped findings with the baseline. Returns one problem per area and rule
 * whose count rose, each listing every location of that rule in the area, because the
 * new finding cannot be told apart from the recorded ones.
 */
export function compare(findings, baseline) {
  const problems = [];
  for (const area of Object.keys(findings).sort()) {
    for (const rule of Object.keys(findings[area]).sort()) {
      const locations = findings[area][rule];
      const allowed = baseline[area]?.[rule] ?? 0;
      if (locations.length <= allowed) continue;
      const head =
        allowed === 0
          ? `${area}: ${rule} has ${locations.length} finding(s); none are allowed`
          : `${area}: ${rule} went from ${allowed} to ${locations.length} finding(s)`;
      problems.push(`${head}\n${locations.map((location) => `  ${location}`).join("\n")}`);
    }
  }
  return problems;
}

/** The baseline entries that the findings no longer reach, as `area: rule is n, baseline m`. */
export function slack(findings, baseline) {
  const lines = [];
  for (const area of Object.keys(baseline).sort()) {
    for (const rule of Object.keys(baseline[area]).sort()) {
      const now = findings[area]?.[rule]?.length ?? 0;
      if (now < baseline[area][rule]) lines.push(`${area}: ${rule} is ${now}, baseline ${baseline[area][rule]}`);
    }
  }
  return lines;
}

function runBiome() {
  const result = spawnSync(BIOME, ["lint", "--max-diagnostics=none", "--reporter=json", "."], { cwd: ROOT, encoding: "utf8", maxBuffer: 256 * 1024 * 1024 });
  if (result.error) throw new Error(`Could not run Biome (${result.error.message}). Run \`pnpm install\` first.`);
  // Biome exits 1 when it reports an error-level finding; its JSON is still complete.
  let report;
  try {
    report = JSON.parse(result.stdout);
  } catch {
    throw new Error(`Biome did not print a report (exit ${result.status}).\n${result.stderr}`);
  }
  return report.diagnostics ?? [];
}

function main(args) {
  const { findings, other } = group(runBiome());
  if (other.length > 0) {
    console.error(other.join("\n"));
    console.error("\nBiome reported a problem that is not a lint finding; fix it before the counts can be trusted.");
    return 1;
  }
  if (args.includes("--update")) {
    writeFileSync(BASELINE, `${JSON.stringify(countsOf(findings), null, 2)}\n`);
    console.log("Wrote scripts/ci/lint.baseline.json.");
    return 0;
  }
  const baseline = JSON.parse(readFileSync(BASELINE, "utf8"));
  const problems = compare(findings, baseline);
  if (problems.length === 0) {
    console.log("Lint check passed: no area has more findings of a rule than the baseline records.");
    const loose = slack(findings, baseline);
    if (loose.length > 0) {
      console.log(`\nThe baseline allows more than the tree has. Run \`pnpm lint --update\` and commit it:\n${loose.map((line) => `  ${line}`).join("\n")}`);
    }
    return 0;
  }
  console.error(problems.join("\n\n"));
  console.error("\nRun `pnpm exec biome lint <file>` to see each finding and its explanation, then fix the new one.");
  console.error("If the increase is agreed, run `pnpm lint --update` and commit the baseline.");
  return 1;
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  try {
    process.exitCode = main(process.argv.slice(2));
  } catch (error) {
    console.error(error.message);
    process.exitCode = 1;
  }
}
