// Checks the scene definitions in scenes.mjs without a browser. The unit tests run it
// (test/scenes.test.mjs), and `pnpm scenes` runs it before starting Playwright, so a
// malformed scene fails before anything is built or captured.
import { routeTable } from "../src/routes.ts";
import { INVARIANT_RULE_IDS } from "./invariants.mjs";
import { scenes, viewports } from "./scenes.mjs";

const oneLine = (text) =>
  String(text ?? "")
    .split(/\s+/)
    .filter(Boolean)
    .join(" ");

/** Returns a description of every problem found in `list`; an empty array means the scenes are valid. */
export function sceneProblems(list = scenes) {
  const routes = new Set(routeTable.map((entry) => entry.name));
  const byName = new Map(list.map((scene) => [scene.name, scene]));
  const problems = [];
  for (const scene of list) {
    if (!/^[a-z0-9]+(-[a-z0-9]+)*$/.test(scene.name ?? "")) problems.push(`scene name ${scene.name} must be lowercase words joined by hyphens`);
    if (!routes.has(scene.route)) problems.push(`scene ${scene.name} opens unknown route ${scene.route}`);
    const sizes = scene.viewports ?? [];
    if (!sizes.length || sizes.some((size) => !(size in viewports)) || new Set(sizes).size !== sizes.length)
      problems.push(`scene ${scene.name} needs distinct viewports from ${Object.keys(viewports).join(", ")}`);
    const description = oneLine(scene.description);
    if (!description) problems.push(`scene ${scene.name} needs a description`);
    else if (/[.!?]\s+\S/.test(description)) problems.push(`scene ${scene.name} should have a one-sentence description`);
    if (scene.skipInvariants !== undefined) {
      const skipped = scene.skipInvariants;
      if (!Array.isArray(skipped) || skipped.some((id) => !INVARIANT_RULE_IDS.has(id)) || new Set(skipped).size !== skipped.length) {
        problems.push(`scene ${scene.name} skipInvariants must list distinct rules from ${[...INVARIANT_RULE_IDS].join(", ")}`);
      }
    }
    if (scene.coveredBy !== undefined) {
      const cover = byName.get(scene.coveredBy);
      if (!cover) problems.push(`scene ${scene.name} is covered by unknown scene ${scene.coveredBy}`);
      else if (cover.coveredBy) problems.push(`scene ${scene.name} is covered by ${cover.name}, which takes no screenshot itself`);
      else {
        const missing = sizes.filter((size) => !(cover.viewports ?? []).includes(size));
        if (missing.length) problems.push(`scene ${scene.name} is covered by ${cover.name}, which is not captured at ${missing.join(", ")}`);
      }
    }
  }
  const names = list.map((scene) => scene.name);
  for (const name of new Set(names.filter((name, index) => names.indexOf(name) !== index))) problems.push(`scene ${name} is listed twice`);
  return problems;
}
