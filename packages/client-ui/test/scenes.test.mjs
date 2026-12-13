import test from "node:test";
import assert from "node:assert/strict";
import { routeTable } from "../src/routes.ts";
import { sceneProblems } from "../scenes/check.mjs";
import { scenes } from "../scenes/scenes.mjs";

test("the scenes are named, routed, sized and described correctly", () => {
  assert.deepEqual(sceneProblems(), []);
});

test("every route of the UI has at least one scene", () => {
  const covered = new Set(scenes.map((scene) => scene.route));
  const uncovered = routeTable.filter((entry) => !covered.has(entry.name)).map((entry) => entry.pattern);
  assert.deepEqual(uncovered, [], "add a scene in scenes/scenes.mjs for each route listed here");
});

test("scenes name their viewports, setup, target and a way to know they are ready", () => {
  for (const scene of scenes) {
    for (const member of ["setup", "target", "ready"]) assert.equal(typeof scene[member], "function", `${scene.name}.${member}`);
    assert.ok(scene.mask === undefined || typeof scene.mask === "function", `${scene.name}.mask`);
    assert.ok(scene.actions === undefined || typeof scene.actions === "function", `${scene.name}.actions`);
  }
});

test("the scene check reports malformed scenes", () => {
  const scene = (fields) => ({ route: "chats", viewports: ["desktop"], description: "A screen.", ...fields });
  const problems = sceneProblems([
    scene({ name: "Bad_Name" }),
    scene({ name: "lost", route: "nowhere" }),
    scene({ name: "sized", viewports: ["desktop", "desktop"] }),
    scene({ name: "wordy", description: "One. Two." }),
    scene({ name: "silent", description: "" }),
    scene({ name: "twice" }),
    scene({ name: "twice" }),
  ]);
  assert.deepEqual(problems, [
    "scene name Bad_Name must be lowercase words joined by hyphens",
    "scene lost opens unknown route nowhere",
    "scene sized needs distinct viewports from desktop, narrow, compact",
    "scene wordy should have a one-sentence description",
    "scene silent needs a description",
    "scene twice is listed twice",
  ]);
});

test("a covered scene names a captured scene with all of its viewports", () => {
  const scene = (fields) => ({ route: "chats", viewports: ["desktop"], description: "A screen.", ...fields });
  const problems = sceneProblems([
    scene({ name: "base", viewports: ["desktop", "narrow"] }),
    scene({ name: "fine", coveredBy: "base" }),
    scene({ name: "orphan", coveredBy: "missing" }),
    scene({ name: "chain", coveredBy: "fine" }),
    scene({ name: "wider", viewports: ["desktop", "compact"], coveredBy: "base" }),
    scene({ name: "unsized", viewports: undefined }),
    scene({ name: "onunsized", coveredBy: "unsized" }),
  ]);
  assert.deepEqual(problems, [
    "scene orphan is covered by unknown scene missing",
    "scene chain is covered by fine, which takes no screenshot itself",
    "scene wider is covered by base, which is not captured at compact",
    "scene unsized needs distinct viewports from desktop, narrow, compact",
    "scene onunsized is covered by unsized, which is not captured at desktop",
  ]);
});

test("skipInvariants rejects unknown or duplicate invariant rules", () => {
  const scene = (fields) => ({ route: "chats", viewports: ["desktop"], description: "A screen.", ...fields });
  const problems = sceneProblems([
    scene({ name: "good", skipInvariants: ["loaded-images"] }),
    scene({ name: "unknown", skipInvariants: ["not-a-rule"] }),
    scene({ name: "dup", skipInvariants: ["loaded-images", "loaded-images"] }),
  ]);
  assert.equal(problems.length, 2);
  assert.match(problems[0], /scene unknown skipInvariants must list distinct rules/);
  assert.match(problems[1], /scene dup skipInvariants must list distinct rules/);
});
