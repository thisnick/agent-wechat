#!/usr/bin/env node
// Runs the UI scenes with Playwright and prints how long they took. Screenshots stay
// in .scenes/screenshots; CI compares them with main's (compare-screenshots.mjs).
// Usage: node scripts/scenes.mjs [playwright test arguments, e.g. --grep chat-list]
// Prerequisites are in scripts/harness.mjs.
import { rm } from "node:fs/promises";
import { join } from "node:path";
import { elapsed, packageDir, playwright, prepare } from "./harness.mjs";
import { sceneProblems } from "../scenes/check.mjs";

const started = Date.now();
// `pnpm scenes -- --grep x` forwards the separator too.
const args = process.argv.slice(2);
if (args[0] === "--") args.shift();

// Fail on a malformed scene before building anything.
const problems = sceneProblems();
if (problems.length) {
  console.error(`Scene problems:\n${problems.map((problem) => `- ${problem}`).join("\n")}`);
  process.exit(1);
}

// Only this run's screenshots and invariants, so comparing two runs shows removed scenes as removed.
await rm(join(packageDir, ".scenes/screenshots"), { recursive: true, force: true });
await rm(join(packageDir, ".scenes/invariants"), { recursive: true, force: true });

const prepared = await prepare();
if (prepared !== 0) process.exit(prepared);

const code = await playwright("scenes/playwright.config.mjs", args);
console.log(`\nScenes ${code === 0 ? "finished" : "failed"} in ${elapsed(Date.now() - started)} (including builds).`);
if (!process.env.CI) console.log(`Screenshots: ${join(packageDir, ".scenes/screenshots")}`);
process.exit(code);
