// Playwright configuration for the UI scenes. `pnpm scenes` runs it; see scripts/scenes.mjs.
//
// Everything that could make two runs differ is pinned here or in capture.spec.mjs:
// isolated workers, one fixed locale, time zone, colour scheme, pixel ratio and motion
// setting, and no network beyond loopback. Nothing is uploaded: CI compares the
// screenshots with main's (see .github/workflows/ui-screenshots.yml).
import { availableParallelism } from "node:os";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { defineConfig } from "@playwright/test";

const here = dirname(fileURLToPath(import.meta.url));
/** Gitignored: results, the HTML report and the PNGs kept for local debugging. */
const outputRoot = resolve(here, "../.scenes");

export default defineConfig({
  testDir: here,
  testMatch: "capture.spec.mjs",
  globalSetup: join(here, "global-setup.mjs"),
  outputDir: join(outputRoot, "results"),
  fullyParallel: true,
  // A scene spends about half its time waiting for its restored hub to reconnect, so
  // half again as many workers as CPUs keeps them busy, up to a dozen browsers and hubs
  // at a time. `--workers` overrides it.
  workers: Math.min(12, Math.ceil(availableParallelism() * 1.5)),
  retries: process.env.CI ? 1 : 0,
  timeout: 90_000,
  expect: { timeout: 15_000 },
  reporter: [[process.env.CI ? "dot" : "list"], ["html", { open: "never", outputFolder: join(outputRoot, "report") }]],
  use: {
    locale: "en-US",
    timezoneId: "UTC",
    colorScheme: "light",
    reducedMotion: "reduce",
    deviceScaleFactor: 1,
    trace: "retain-on-failure",
    // Reduce text rendering differences between machines.
    launchOptions: { args: ["--disable-lcd-text", "--font-render-hinting=none", "--force-color-profile=srgb", "--disable-gpu", "--disable-gpu-compositing"] },
  },
});
