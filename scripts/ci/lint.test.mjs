import assert from "node:assert/strict";
import { test } from "node:test";

import { areaOf, compare, countsOf, group, slack } from "./lint.mjs";

const finding = (path, rule, line = 1) => ({ category: `lint/${rule}`, location: { path, start: { line } } });

test("an area is a package, or the first folder outside packages", () => {
  assert.equal(areaOf("packages/client-ui/src/main.tsx"), "packages/client-ui");
  assert.equal(areaOf("scripts/ci/lint.mjs"), "scripts");
  assert.equal(areaOf("docs/plugins/remark-mermaid.mjs"), "docs");
});

test("groups findings by area and rule, and sets other diagnostics aside", () => {
  const { findings, other } = group([
    finding("packages/shared/src/a.ts", "suspicious/noExplicitAny", 3),
    finding("packages/shared/src/b.ts", "suspicious/noExplicitAny", 9),
    finding("scripts/ci/x.mjs", "style/useConst"),
    { category: "deserialize", message: "deprecated field", location: { path: "biome.json" } },
    { category: "lint/style/useConst", message: "no path" },
  ]);
  assert.deepEqual(findings, {
    "packages/shared": { "suspicious/noExplicitAny": ["packages/shared/src/a.ts:3", "packages/shared/src/b.ts:9"] },
    scripts: { "style/useConst": ["scripts/ci/x.mjs:1"] },
  });
  assert.equal(other.length, 2);
});

test("counts are sorted by area and rule", () => {
  const counts = countsOf({ scripts: { "b/rule": ["x:1"], "a/rule": ["x:2", "x:3"] }, docs: { "a/rule": ["y:1"] } });
  assert.deepEqual(Object.keys(counts), ["docs", "scripts"]);
  assert.deepEqual(Object.entries(counts.scripts), [
    ["a/rule", 2],
    ["b/rule", 1],
  ]);
});

test("a count may stay or fall, but not rise", () => {
  const baseline = { scripts: { "a/rule": 2 } };
  assert.deepEqual(compare({ scripts: { "a/rule": ["x:1", "x:2"] } }, baseline), []);
  assert.deepEqual(compare({ scripts: { "a/rule": ["x:1"] } }, baseline), []);
  assert.deepEqual(compare({}, baseline), []);
  const [problem] = compare({ scripts: { "a/rule": ["x:1", "x:2", "x:3"] } }, baseline);
  assert.match(problem, /scripts: a\/rule went from 2 to 3/);
  assert.ok(problem.includes("\n  x:3"));
});

test("a rule or area missing from the baseline allows no findings", () => {
  assert.match(compare({ scripts: { "b/rule": ["x:1"] } }, { scripts: { "a/rule": 2 } })[0], /none are allowed/);
  assert.match(compare({ docs: { "a/rule": ["y:1"] } }, { scripts: { "a/rule": 2 } })[0], /docs: a\/rule has 1 finding/);
});

test("slack lists baseline entries the findings no longer reach", () => {
  const baseline = { scripts: { "a/rule": 2, "b/rule": 1 }, docs: { "a/rule": 1 } };
  assert.deepEqual(slack({ scripts: { "a/rule": ["x:1", "x:2"], "b/rule": ["x:3"] }, docs: { "a/rule": ["y:1"] } }, baseline), []);
  assert.deepEqual(slack({ scripts: { "a/rule": ["x:1"] } }, baseline), [
    "docs: a/rule is 0, baseline 1",
    "scripts: a/rule is 1, baseline 2",
    "scripts: b/rule is 0, baseline 1",
  ]);
});
