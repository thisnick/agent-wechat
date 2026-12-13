// Captures every scene at each of its viewports. A fresh simulator hub backs every
// test, so a scene sees only the data its own setup created, in the same order each
// run. The standard world is built once per worker and each scene gets its own copy
// (seed.mjs `snapshot`). The UI is built once per run (global-setup.mjs) and served
// once per worker (server.mjs).
//
// Screenshots are taken with argosScreenshot from @argos-ci/playwright, an open-source
// helper that waits for the page to be stable (fonts, images, busy markers), pauses
// GIFs and applies masks before calling Playwright. It only writes files; nothing is
// uploaded (playwright.config.mjs has no upload reporter).
import { copyFile, mkdir, mkdtemp, rm } from "node:fs/promises";
import { tmpdir } from "node:os";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { test as base, expect } from "@playwright/test";
import { argosScreenshot } from "@argos-ci/playwright";
import { formatRoute } from "../src/routes.ts";
import { FIXED_TIME, scenes, viewports } from "./scenes.mjs";
import { uiBundle } from "./shared.mjs";
import { startUiServer } from "./server.mjs";
import { seeder, templateStore } from "./seed.mjs";
import { settle, trackRequests } from "./settle.mjs";
import { startStack } from "./stack.mjs";

/**
 * Translations captured after English. Each scene runs and is checked in English,
 * then switches language in place (as another window changing the setting would)
 * and is captured again as `<scene>@<viewport>@<language>`, at one viewport only:
 * see translationViewport.
 */
const TRANSLATIONS = ["zh-CN"];

/**
 * The one viewport a scene is captured at in each translation: desktop, which shows
 * the most text at once, or the scene's first viewport if it has no desktop one.
 * Layout at the smaller sizes is reviewed in English.
 */
function translationViewport(scene) {
  return scene.viewports.includes("desktop") ? "desktop" : scene.viewports[0];
}

/** Gitignored, next to the Playwright results; see playwright.config.mjs. */
const outputRoot = resolve(dirname(fileURLToPath(import.meta.url)), "../.scenes");

/** Frozen text and motion: nothing may change between the page settling and the screenshot. */
const FREEZE_CSS = `
*, *::before, *::after {
  animation: none !important;
  transition: none !important;
  scroll-behavior: auto !important;
  caret-color: transparent !important;
}
`;

const test = base.extend({
  ui: [
    async ({}, use) => {
      const server = await startUiServer({ bundle: uiBundle });
      await use(server);
      await server.close();
    },
    { scope: "worker" },
  ],
  /**
   * Starts each scene's stack on the worker's hub data directory and points the UI at
   * it. The path is the same for every scene in the worker because a world saved from
   * it (`templates`) restores only at the path it was saved from.
   */
  hubs: [
    async ({ ui }, use) => {
      const root = await mkdtemp(join(tmpdir(), "agentwechat-scenes-"));
      try {
        await use({
          templates: templateStore(join(root, "worlds")),
          async start() {
            const stack = await startStack({ dataDir: join(root, "hub") });
            ui.attach(stack);
            return stack;
          },
          async stop(stack) {
            ui.attach(null);
            await stack.stop();
          },
        });
      } finally {
        await rm(root, { recursive: true, force: true });
      }
    },
    { scope: "worker" },
  ],
  stack: async ({ hubs }, use) => {
    const stack = await hubs.start();
    try {
      await use(stack);
    } finally {
      await hubs.stop(stack);
    }
  },
  context: async ({ context }, use) => {
    // The scenes are offline: only the scenes server on loopback may be reached.
    await context.route(
      (url) => ["http:", "https:", "ws:", "wss:"].includes(url.protocol) && !["127.0.0.1", "localhost"].includes(url.hostname),
      (route) => route.abort("blockedbyclient"),
    );
    // Dates and times follow the simulator's clock; timers keep running.
    await context.clock.setFixedTime(FIXED_TIME);
    await context.addInitScript((css) => {
      const style = document.createElement("style");
      style.textContent = css;
      document.addEventListener("DOMContentLoaded", () => document.head.append(style), { once: true });
    }, FREEZE_CSS);
    await use(context);
  },
});

/**
 * Marks animated images so the screenshot shows their first frame, not whichever
 * frame happened to be playing.
 *
 * argosScreenshot pauses GIFs before each screenshot, but it recognises one only by a `.gif` or
 * `data:image/gif` URL, or by `data-image-type="gif"`. The UI shows stickers and other
 * media from `blob:` URLs, so each GIF among those is marked here by its file header.
 * Returns the labels of the images in view that it marked this time.
 */
async function markBlobGifs(page) {
  return page.evaluate(async () => {
    const marked = await Promise.all(
      [...document.images].map(async (image) => {
        const source = image.currentSrc || image.src;
        if (!source.startsWith("blob:") || image.getAttribute("data-image-type") === "gif") return null;
        try {
          const header = await (await fetch(source)).blob().then((blob) => blob.slice(0, 6).text());
          if (header !== "GIF87a" && header !== "GIF89a") return null;
          image.setAttribute("data-image-type", "gif");
          return image;
        } catch {
          // A revoked URL can no longer be read; leave that image unmarked.
          return null;
        }
      }),
    );
    const images = marked.filter((image) => image !== null);
    if (!images.length) return [];
    // Its first callback reports every image still in the page.
    const inView = await new Promise((resolve) => {
      const observer = new IntersectionObserver((entries) => {
        observer.disconnect();
        resolve(entries.filter((entry) => entry.isIntersecting).map((entry) => entry.target));
      });
      for (const image of images) observer.observe(image);
    });
    return inView.map((image) => image.alt || image.currentSrc || image.src);
  });
}

/**
 * Freezes every loaded `<video>` on its initial frame with settled native controls so
 * playback progress, ended-state icon flips, UA shadow-DOM fade transitions and residual
 * control focus cannot drift between runs or between English and translated captures.
 *
 * Runs from `argosScreenshot`'s `beforeScreenshot` hook (after `disableHover` moves the
 * pointer off any control button) without changing how scenes load and play videos during
 * `ready()` and `actions()`.
 */
async function freezeVideos(page) {
  await page.evaluate(async () => {
    const isFreezeTarget = (video) => {
      if ((!video.currentSrc && !video.src && !video.srcObject) || video.error) return false;
      if (!video.srcObject && video.preload === "none" && video.paused && !video.autoplay && video.readyState === 0) return false;
      return true;
    };
    const requiredReadyState = (video) =>
      !video.srcObject && video.paused && !video.autoplay && video.poster && video.preload === "metadata"
        ? HTMLMediaElement.HAVE_METADATA
        : HTMLMediaElement.HAVE_CURRENT_DATA;
    const videos = [...document.querySelectorAll("video")].filter(isFreezeTarget);
    if (!videos.length) return;
    const unready = videos.filter((video) => video.readyState < requiredReadyState(video));
    const inViewSet = unready.length
      ? new Set(
          await new Promise((resolve) => {
            let settled = false;
            const finish = (targets) => {
              if (settled) return;
              settled = true;
              observer.disconnect();
              resolve(targets);
            };
            const observer = new IntersectionObserver((entries) => {
              finish(
                entries
                  .filter((entry) => entry.isIntersecting && entry.intersectionRect.width > 0 && entry.intersectionRect.height > 0)
                  .map((entry) => entry.target),
              );
            });
            for (const video of unready) observer.observe(video);
            requestAnimationFrame(() =>
              requestAnimationFrame(() => {
                if (!unready.some((video) => video.isConnected)) finish([]);
              }),
            );
          }),
        )
      : null;
    await Promise.all(
      videos.map(async (video) => {
        const minReady = requiredReadyState(video);
        if (video.readyState < minReady) {
          if (!inViewSet?.has(video)) return;
          await new Promise((resolve) => {
            const done = () => {
              clearTimeout(timer);
              video.removeEventListener("loadedmetadata", done);
              video.removeEventListener("loadeddata", done);
              video.removeEventListener("canplay", done);
              video.removeEventListener("error", done);
              resolve();
            };
            const timer = setTimeout(done, 5000);
            if (minReady <= HTMLMediaElement.HAVE_METADATA) video.addEventListener("loadedmetadata", done, { once: true });
            video.addEventListener("loadeddata", done, { once: true });
            video.addEventListener("canplay", done, { once: true });
            video.addEventListener("error", done, { once: true });
          });
        }
        const wasPlaying = !video.paused;
        if (wasPlaying) {
          await new Promise((resolve) => {
            const done = () => {
              clearTimeout(timer);
              video.removeEventListener("pause", done);
              resolve();
            };
            const timer = setTimeout(done, 1000);
            video.addEventListener("pause", done, { once: true });
            video.pause();
          });
        } else if (video.autoplay && video.networkState !== HTMLMediaElement.NETWORK_EMPTY) {
          // Disarm HTMLMediaElement's internal autoplaying flag so the element cannot
          // start playing if HAVE_ENOUGH_DATA arrives later during screenshot capture.
          video.pause();
        }
        // Clear focus left inside the `<video>`'s UA shadow DOM (such as the native
        // overflow button after fullscreen menu tests) without disturbing focus elsewhere.
        const wasFocused = document.activeElement === video;
        if (wasFocused) video.blur();
        const canSeek = !video.srcObject && Number.isFinite(video.duration) && video.seekable.length > 0;
        const start = canSeek ? video.seekable.start(0) : 0;
        // Rewind any video that auto-played, played, ended or moved past `start`; keep
        // unplayed poster/preload-metadata videos at `start` untouched so posters stay.
        const needsSeek = canSeek && (video.autoplay || video.ended || video.played.length > 0 || Math.abs(video.currentTime - start) > 1e-4);
        // Chromium fades native `<video controls>` inside a closed UA shadow DOM using
        // 0.25s–1s opacity transitions that page CSS and Playwright's `animations: "disabled"`
        // do not pierce. Resetting `controls` synchronously while paused restores full
        // opacity and lays out the timeline track BEFORE seeking, so `RenderBarSegments()`
        // always computes the thumb-adjusted segment width with a non-zero `TrackWidth()`.
        if (video.controls && (wasPlaying || wasFocused || needsSeek)) {
          video.controls = false;
          void video.offsetHeight;
          video.controls = true;
          void video.offsetHeight;
        }
        if (needsSeek) {
          await new Promise((resolve) => {
            const done = () => {
              clearTimeout(timer);
              video.removeEventListener("seeked", done);
              video.removeEventListener("error", done);
              resolve();
            };
            const timer = setTimeout(done, 2000);
            video.addEventListener("seeked", done, { once: true });
            video.addEventListener("error", done, { once: true });
            video.currentTime = start;
            if (!video.seeking) done();
          });
        }
      }),
    );
    await new Promise((done) => requestAnimationFrame(() => requestAnimationFrame(done)));
  });
}

/**
 * Returns labels of `<video>` elements in view that are still playing, ended, seeking,
 * or not yet decoded after capture — meaning they loaded or resumed after `freezeVideos()`.
 */
async function activeVideosInView(page) {
  return page.evaluate(async () => {
    const active = [...document.querySelectorAll("video")].filter((video) => {
      if ((!video.currentSrc && !video.src && !video.srcObject) || video.error) return false;
      if (!video.srcObject && video.preload === "none" && video.paused && !video.autoplay && video.readyState === 0) return false;
      const requiredReadyState =
        !video.srcObject && video.paused && !video.autoplay && video.poster && video.preload === "metadata"
          ? HTMLMediaElement.HAVE_METADATA
          : HTMLMediaElement.HAVE_CURRENT_DATA;
      return !video.paused || video.ended || video.seeking || video.readyState < requiredReadyState;
    });
    if (!active.length) return [];
    const inView = await new Promise((resolve) => {
      let settled = false;
      const finish = (targets) => {
        if (settled) return;
        settled = true;
        observer.disconnect();
        resolve(targets);
      };
      const observer = new IntersectionObserver((entries) => {
        finish(
          entries.filter((entry) => entry.isIntersecting && entry.intersectionRect.width > 0 && entry.intersectionRect.height > 0).map((entry) => entry.target),
        );
      });
      for (const video of active) observer.observe(video);
      requestAnimationFrame(() =>
        requestAnimationFrame(() => {
          if (!active.some((video) => video.isConnected)) finish([]);
        }),
      );
    });
    return inView.map((video) => video.getAttribute("aria-label") || video.className || video.currentSrc || video.src || "video");
  });
}

for (const scene of scenes) {
  for (const viewport of scene.viewports) {
    test.describe(scene.name, () => {
      test.use({ viewport: viewports[viewport], hasTouch: viewport === "compact" });
      test(`${scene.name}@${viewport}`, async ({ page, ui, stack, hubs }, testInfo) => {
        const errors = [];
        page.on("pageerror", (error) => errors.push(error.message));
        const requests = trackRequests(page);
        const sim = seeder(stack, { templates: hubs.templates });
        const world = await scene.setup(sim);
        await scene.prepare?.({ page, world });
        const route = { name: scene.route, server: stack.hub.serverId, ...scene.target(world) };
        if (scene.start) {
          await page.goto(`${ui.origin}/${formatRoute({ name: scene.start, server: stack.hub.serverId, ...scene.target(world) })}`);
          await page.waitForFunction(() => !!document.querySelector(".shell, .onboarding-shell") && !document.body.innerText.includes("Opening AgentWechat"));
          await page.evaluate((hash) => {
            location.hash = hash;
          }, formatRoute(route));
        } else {
          await page.goto(`${ui.origin}/${formatRoute(route)}`);
        }
        await scene.ready({ page, expect, world });
        if (scene.actions) {
          // Act on a settled page. A click or hover scrolls its target into view only when it
          // is not already visible, so acting while photos load or the chat is still scrolling
          // leaves the chat behind a dialog at a different position from run to run.
          await settle(page, requests, sim.avatarInitials);
          await scene.actions({ page, expect, world });
        }
        await settle(page, requests, sim.avatarInitials);
        const capture = async (name) => {
          await markBlobGifs(page);
          const attachments = await argosScreenshot(page, name, {
            // Without an upload reporter the helper writes to `root`; keep it in the
            // test's (gitignored) results instead of ./screenshots.
            root: testInfo.outputPath("argos"),
            // Moving the pointer to suppress hover would move an active drag too.
            disableHover: !scene.preservePointer,
            beforeScreenshot: async () => {
              await freezeVideos(page);
              await requests.idle();
            },
            mask: scene.mask?.(page, world) ?? [],
            maskColor: "#000000",
          });
          // A GIF in view that is unmarked until now loaded after the page settled, so the
          // screenshot showed it playing or not loaded yet: settle() did not wait for it.
          expect(await markBlobGifs(page), "GIFs in view that loaded after the page settled").toEqual([]);
          expect(await activeVideosInView(page), "videos in view that loaded or resumed playing during capture").toEqual([]);
          // Keep a copy outside Playwright's result folders for looking at locally.
          const png = attachments.find((attachment) => attachment.contentType === "image/png");
          if (png) {
            await mkdir(join(outputRoot, "screenshots"), { recursive: true });
            await copyFile(png.path, join(outputRoot, "screenshots", `${name}.png`));
          }
        };
        // A covered scene only runs its checks; the scene it names takes the screenshot.
        const name = `${scene.name}@${viewport}`;
        if (!scene.coveredBy) await capture(name);
        const translations = scene.coveredBy || viewport !== translationViewport(scene) ? [] : TRANSLATIONS;
        for (const language of translations) {
          await page.evaluate((language) => {
            localStorage.setItem("agentwechat-lang", language);
            dispatchEvent(new StorageEvent("storage", { key: "agentwechat-lang", newValue: language }));
          }, language);
          await page.waitForFunction((language) => document.documentElement.lang === language, language);
          await settle(page, requests, sim.avatarInitials);
          await capture(`${name}@${language}`);
        }
        expect(errors, "uncaught page errors").toEqual([]);
      });
    });
  }
}
