// Waits for a scene's page to stop changing. Shared by the screenshot scenes
// (capture.spec.mjs) and the recorded journeys (journeys/record.spec.mjs).
import { expect } from "@playwright/test";

/** Resolves once nothing the UI asked the hub for is still in flight. Open event streams do not count. */
export function trackRequests(page) {
  const open = new Set();
  const relevant = (request) => {
    const url = new URL(request.url());
    return ["http:", "https:"].includes(url.protocol) && url.pathname.startsWith("/v1/") && !(request.headers().accept ?? "").includes("text/event-stream");
  };
  page.on("request", (request) => {
    // A reload or new page ends the previous document's requests, but an intercepted
    // one in flight then may never report finishing or failing.
    if (request.isNavigationRequest() && request.frame() === page.mainFrame()) open.clear();
    else if (relevant(request)) open.add(request);
  });
  page.on("requestfinished", (request) => open.delete(request));
  page.on("requestfailed", (request) => open.delete(request));
  return {
    idle: () => expect.poll(() => open.size, { message: "hub requests still in flight" }).toBe(0),
  };
}

/**
 * How many warmed avatars, group pictures and photos in view are still pending. An avatar
 * shows initials until its image arrives, a group's own picture an icon, and a photo a
 * spinner or placeholder. Uses an IntersectionObserver — matching `useVisible` — so a
 * placeholder clipped outside a scroll container (such as an older photo scrolled above
 * `.messages` behind the header), which `useVisible` does not load, isn't counted.
 */
function picturesPendingInView(page, initials) {
  return page.evaluate(
    (initials) =>
      new Promise((resolve) => {
        const candidates = [
          ...new Set([
            ...[...document.querySelectorAll(".avatar")].filter((avatar) => initials.includes(avatar.textContent.trim()) && !avatar.querySelector("img")),
            ...[...document.querySelectorAll(".group-avatar:not(.has-members)")].filter((avatar) => !avatar.querySelector("img")),
            ...document.querySelectorAll(
              ".media-placeholder, .media-frame.is-loading, .media-frame-spinner, .chat-history-file-status .ui-spinner, .chat-history-large-status .ui-spinner, .fav-file-actions .ui-spinner, .fav-video-loading .ui-spinner, .article-status .ui-spinner, .red-packet-status .ui-spinner",
            ),
          ]),
        ];
        if (!candidates.length) return resolve(0);
        let settled = false;
        const finish = (count) => {
          if (settled) return;
          settled = true;
          observer.disconnect();
          resolve(count);
        };
        const observer = new IntersectionObserver((entries) => {
          finish(entries.filter((entry) => entry.isIntersecting && entry.intersectionRect.width > 0 && entry.intersectionRect.height > 0).length);
        });
        for (const element of candidates) observer.observe(element);
        // If every observed target unmounts before the first observation frame, Chromium
        // drops them without invoking the callback. Leave mounted targets to the observer
        // so clipped placeholders are never counted as pending if the callback arrives late.
        requestAnimationFrame(() =>
          requestAnimationFrame(() => {
            if (!candidates.some((element) => element.isConnected)) finish(0);
          }),
        );
      }),
    initials,
  );
}

/**
 * How many sticker placeholders are in view. A sticker (`StickerImage`) shows a
 * placeholder until its image arrives, and asks the hub for it only once an
 * IntersectionObserver reports it in view, a frame or more after it appears. This
 * uses an IntersectionObserver too, so a sticker clipped by its scrolled grid, which
 * never loads, isn't counted. Its first callback reports every placeholder still in
 * the page.
 */
function stickerPlaceholdersInView(page) {
  return page.evaluate(
    () =>
      new Promise((resolve) => {
        const placeholders = [...document.querySelectorAll(".sticker-unloaded")];
        if (!placeholders.length) return resolve(0);
        const observer = new IntersectionObserver((entries) => {
          observer.disconnect();
          resolve(entries.filter((entry) => entry.isIntersecting).length);
        });
        for (const placeholder of placeholders) observer.observe(placeholder);
      }),
  );
}

/**
 * Shared browser-side media lifecycle helper for `<video>` and `<audio>` so `settle()`,
 * `freezeVideos()`, `freezeAudios()`, `activeVideosInView()`, and `activeAudiosInView()`
 * agree on which media elements count, their required `readyState`, pending
 * `relayoutNativeControls` nudges, and in-view filtering via `IntersectionObserver`.
 *
 * - `"pending"`: returns count of in-view elements below required `readyState`, seeking,
 *   or mid-`relayoutNativeControls` nudge (`data-controls-relayout="pending"`).
 * - `"active"`: returns labels of in-view elements still playing, ended, seeking,
 *   mid-relayout nudge, or below required `readyState`.
 * - `"freeze"`: waits for in-view elements to reach required `readyState` and finish any
 *   `relayoutNativeControls` nudge, pauses/disarms autoplay, clears shadow-DOM focus,
 *   rebuilds native `controls` (for videos when moved/focused/playing; for every loaded
 *   audio element so Chromium's `MediaControlsImpl::ComputeWhichControlsFit()` always
 *   computes its responsive control bar against loaded metadata instead of racing
 *   `loadedmetadata` against initial layout), rewinds moved seekable elements to
 *   `seekable.start(0)`, and waits two animation frames.
 */
function runMediaAction(page, kind, mode) {
  return page.evaluate(
    async ({ kind, mode }) => {
      const isAudio = kind === "audio";
      const isTrackable = (el) => {
        if ((!el.currentSrc && !el.src && !el.srcObject) || el.error) return false;
        if (!el.srcObject && el.preload === "none" && el.paused && !el.autoplay && el.readyState === 0) return false;
        return true;
      };
      const requiredReadyState = (el) => {
        if (isAudio) return HTMLMediaElement.HAVE_METADATA;
        return !el.srcObject && el.paused && !el.autoplay && el.poster && el.preload === "metadata"
          ? HTMLMediaElement.HAVE_METADATA
          : HTMLMediaElement.HAVE_CURRENT_DATA;
      };
      const isRelayoutPending = (el) => isAudio && el.dataset.controlsRelayout === "pending";
      const filterInView = (elements) => {
        if (!elements.length) return Promise.resolve([]);
        return new Promise((resolve) => {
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
          for (const element of elements) observer.observe(element);
          requestAnimationFrame(() =>
            requestAnimationFrame(() => {
              if (!elements.some((element) => element.isConnected)) finish([]);
            }),
          );
        });
      };

      const elements = [...document.querySelectorAll(kind)].filter(isTrackable);
      if (mode === "pending") {
        const pending = elements.filter((el) => el.readyState < requiredReadyState(el) || el.seeking || isRelayoutPending(el));
        return (await filterInView(pending)).length;
      }
      if (mode === "active") {
        const active = elements.filter((el) => !el.paused || el.ended || el.seeking || el.readyState < requiredReadyState(el) || isRelayoutPending(el));
        const inView = await filterInView(active);
        return inView.map((el) => el.getAttribute("aria-label") || el.className || el.currentSrc || el.src || kind);
      }
      if (!elements.length) return;
      const unready = elements.filter((el) => el.readyState < requiredReadyState(el));
      const inViewUnready = unready.length ? new Set(await filterInView(unready)) : null;
      await Promise.all(
        elements.map(async (el) => {
          const minReady = requiredReadyState(el);
          if (el.readyState < minReady) {
            if (!inViewUnready?.has(el)) return;
            await new Promise((resolve) => {
              const done = () => {
                clearTimeout(timer);
                el.removeEventListener("loadedmetadata", done);
                el.removeEventListener("loadeddata", done);
                el.removeEventListener("canplay", done);
                el.removeEventListener("error", done);
                resolve();
              };
              const timer = setTimeout(done, 5000);
              if (minReady <= HTMLMediaElement.HAVE_METADATA) el.addEventListener("loadedmetadata", done, { once: true });
              el.addEventListener("loadeddata", done, { once: true });
              el.addEventListener("canplay", done, { once: true });
              el.addEventListener("error", done, { once: true });
            });
          }
          if (isRelayoutPending(el)) {
            const deadline = performance.now() + 1000;
            while (isRelayoutPending(el) && performance.now() < deadline) {
              await new Promise((resolve) => requestAnimationFrame(resolve));
            }
          }
          const wasPlaying = !el.paused;
          if (wasPlaying) {
            await new Promise((resolve) => {
              const done = () => {
                clearTimeout(timer);
                el.removeEventListener("pause", done);
                resolve();
              };
              const timer = setTimeout(done, 1000);
              el.addEventListener("pause", done, { once: true });
              el.pause();
            });
          } else if (el.autoplay && el.networkState !== HTMLMediaElement.NETWORK_EMPTY) {
            // Disarm HTMLMediaElement's internal autoplaying flag so the element cannot
            // start playing if HAVE_ENOUGH_DATA arrives later during screenshot capture.
            el.pause();
          }
          // Clear focus left inside the media element's UA shadow DOM without disturbing
          // focus elsewhere on the page.
          const wasFocused = document.activeElement === el;
          if (wasFocused) el.blur();
          const canSeek = !el.srcObject && Number.isFinite(el.duration) && el.seekable.length > 0;
          const start = canSeek ? el.seekable.start(0) : 0;
          // Rewind any element that auto-played, played, ended or moved past `start`; keep
          // unplayed poster/preload-metadata videos at `start` untouched so posters stay.
          const needsSeek = canSeek && (el.autoplay || el.ended || el.played.length > 0 || Math.abs(el.currentTime - start) > 1e-4);
          // For videos, resetting `controls` synchronously while paused clears Chromium's
          // closed shadow-DOM fade transitions and lays out the timeline track before seeking.
          // For loaded audio elements, always rebuilding `controls` once metadata is loaded
          // makes Chromium run `ComputeWhichControlsFit()` deterministically against the
          // final duration and width.
          const shouldResetControls =
            el.controls && (isAudio ? !el.error && el.readyState >= HTMLMediaElement.HAVE_METADATA : wasPlaying || wasFocused || needsSeek);
          if (shouldResetControls) {
            el.controls = false;
            void el.offsetHeight;
            el.controls = true;
            void el.offsetHeight;
          }
          if (needsSeek) {
            await new Promise((resolve) => {
              const done = () => {
                clearTimeout(timer);
                el.removeEventListener("seeked", done);
                el.removeEventListener("error", done);
                resolve();
              };
              const timer = setTimeout(done, 2000);
              el.addEventListener("seeked", done, { once: true });
              el.addEventListener("error", done, { once: true });
              el.currentTime = start;
              if (!el.seeking) done();
            });
          }
        }),
      );
      await new Promise((done) => requestAnimationFrame(() => requestAnimationFrame(done)));
    },
    { kind, mode },
  );
}

function videosPendingInView(page) {
  return runMediaAction(page, "video", "pending");
}

function audiosPendingInView(page) {
  return runMediaAction(page, "audio", "pending");
}

/**
 * Freezes every loaded `<video>` with settled native controls right before screenshot
 * capture so playback progress, ended-state icon flips, UA shadow-DOM fade transitions
 * and residual control focus cannot drift between runs or translated captures.
 */
export function freezeVideos(page) {
  return runMediaAction(page, "video", "freeze");
}

/**
 * Returns labels of `<video>` elements in view that are still playing, ended, seeking,
 * or below their required `readyState` after capture.
 */
export function activeVideosInView(page) {
  return runMediaAction(page, "video", "active");
}

/**
 * Freezes every loaded `<audio>` with settled native controls right before screenshot
 * capture so Chromium computes its responsive control bar deterministically against
 * loaded metadata instead of racing `loadedmetadata` against initial layout.
 */
export function freezeAudios(page) {
  return runMediaAction(page, "audio", "freeze");
}

/**
 * Returns labels of `<audio>` elements in view that are still playing, ended, seeking,
 * mid-relayout nudge, or missing metadata (`HAVE_METADATA`) after capture.
 */
export function activeAudiosInView(page) {
  return runMediaAction(page, "audio", "active");
}

/**
 * Rounds the size of every loaded image to whole pixels, then waits for the page to follow.
 *
 * argosScreenshot rounds them too, but takes the screenshot right after. A photo that grows
 * by a fraction of a pixel can make its message list one pixel taller, and a list kept at its
 * end scrolls that pixel a frame later, so the screenshot showed the list before or after the
 * scroll. With the sizes already rounded, argosScreenshot changes nothing.
 */
export function roundImageSizes(page) {
  return page.evaluate(async () => {
    const original = new Map();
    for (const image of document.images) {
      if (!image.complete || image.naturalWidth === 0) continue;
      original.set(image, [image.style.width, image.style.height]);
      image.style.width = `${image.offsetWidth}px`;
      image.style.height = `${image.offsetHeight}px`;
    }
    window.__sceneImageSizes = original;
    // The list learns of its new height from a ResizeObserver. The browser reports to
    // observers in the order they were created, so once a new one has been told, the list has
    // been too. Frames alone don't show that: two could pass before the list was told.
    await new Promise((done) => {
      const observer = new ResizeObserver(() => {
        observer.disconnect();
        done();
      });
      observer.observe(document.documentElement);
    });
    await new Promise((done) => requestAnimationFrame(() => requestAnimationFrame(done)));
  });
}

/** Gives images the sizes they had before roundImageSizes. */
export function restoreImageSizes(page) {
  return page.evaluate(() => {
    for (const [image, [width, height]] of window.__sceneImageSizes) {
      image.style.width = width;
      image.style.height = height;
    }
    delete window.__sceneImageSizes;
  });
}

/** Passes through settleOnce before a page that keeps showing new placeholders fails. */
const SETTLE_PASSES = 5;

/**
 * The page has stopped changing: warmed avatars, photos, stickers, videos and audio
 * players shown with metadata loaded, fonts loaded, images decoded, no hub requests
 * pending, two frames painted.
 *
 * Initials of a contact whose avatar the hub has cached, a group picture without an
 * image, any photo or sticker placeholder, a video still decoding its first frame, or
 * an audio player whose metadata/duration has not loaded yet mean "not yet": every photo,
 * sticker, video and audio clip the scenes show is available. The UI only fetches what is
 * on screen (an IntersectionObserver), so what a collapsed pane hides, or what scrolled
 * out of view, is not waited for.
 *
 * A placeholder can first appear during the final frames, when a response that was in
 * flight (a sticker pack list) is shown, and its own request starts a frame or more
 * later. Similarly, `relayoutNativeControls` nudges `<audio>` inline `style.width` two
 * frames after `loadedmetadata` and restores it two frames later. So the checks run again
 * until those frames show no pending media or placeholders.
 */
export async function settle(page, requests, avatarInitials) {
  for (let pass = 1; ; pass++) {
    await settleOnce(page, requests, avatarInitials);
    if (
      !(await picturesPendingInView(page, avatarInitials)) &&
      !(await stickerPlaceholdersInView(page)) &&
      !(await videosPendingInView(page)) &&
      !(await audiosPendingInView(page))
    )
      return;
    if (pass === SETTLE_PASSES) throw new Error(`The page still showed new placeholders after settling ${SETTLE_PASSES} times`);
  }
}

async function settleOnce(page, requests, avatarInitials) {
  await expect.poll(() => picturesPendingInView(page, avatarInitials), { message: "pictures or placeholders in view still loading" }).toBe(0);
  await expect.poll(() => stickerPlaceholdersInView(page), { message: "stickers in view still loading; a scene shows only stickers that load" }).toBe(0);
  await expect.poll(() => videosPendingInView(page), { message: "videos in view still decoding first frame" }).toBe(0);
  await expect.poll(() => audiosPendingInView(page), { message: "audio players in view still loading metadata" }).toBe(0);
  await page.evaluate(() => document.fonts.ready);
  await page.evaluate(() => Promise.all([...document.images].map((image) => image.decode().catch(() => {}))));
  await requests.idle();
  await page.evaluate(() => new Promise((done) => requestAnimationFrame(() => requestAnimationFrame(done))));
  await requests.idle();
}
