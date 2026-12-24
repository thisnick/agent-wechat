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
 * Shared browser-side video lifecycle helper so `settle()`, `freezeVideos()` and
 * `activeVideosInView()` agree on a single definition of which `<video>` elements count,
 * their required `readyState`, and how in-view filtering via `IntersectionObserver` works.
 *
 * - `"pending"`: returns count of in-view videos below their required `readyState`.
 * - `"active"`: returns labels of in-view videos still playing, ended, seeking or unready.
 * - `"freeze"`: pauses/disarms autoplay, clears shadow-DOM focus, resets native controls
 *   before seeking so Blink's `RenderBarSegments()` has a non-zero `TrackWidth()`, rewinds
 *   seekable videos to `seekable.start(0)`, and waits two animation frames.
 */
function runVideoAction(page, mode) {
  return page.evaluate(async (mode) => {
    const isTrackableVideo = (video) => {
      if ((!video.currentSrc && !video.src && !video.srcObject) || video.error) return false;
      if (!video.srcObject && video.preload === "none" && video.paused && !video.autoplay && video.readyState === 0) return false;
      return true;
    };
    const requiredReadyState = (video) =>
      !video.srcObject && video.paused && !video.autoplay && video.poster && video.preload === "metadata"
        ? HTMLMediaElement.HAVE_METADATA
        : HTMLMediaElement.HAVE_CURRENT_DATA;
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

    const videos = [...document.querySelectorAll("video")].filter(isTrackableVideo);
    if (mode === "pending") {
      const pending = videos.filter((video) => video.readyState < requiredReadyState(video));
      return (await filterInView(pending)).length;
    }
    if (mode === "active") {
      const active = videos.filter((video) => !video.paused || video.ended || video.seeking || video.readyState < requiredReadyState(video));
      const inView = await filterInView(active);
      return inView.map((video) => video.getAttribute("aria-label") || video.className || video.currentSrc || video.src || "video");
    }
    if (!videos.length) return;
    const unready = videos.filter((video) => video.readyState < requiredReadyState(video));
    const inViewUnready = unready.length ? new Set(await filterInView(unready)) : null;
    await Promise.all(
      videos.map(async (video) => {
        const minReady = requiredReadyState(video);
        if (video.readyState < minReady) {
          if (!inViewUnready?.has(video)) return;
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
  }, mode);
}

function videosPendingInView(page) {
  return runVideoAction(page, "pending");
}

/**
 * Freezes every loaded `<video>` with settled native controls right before screenshot
 * capture so playback progress, ended-state icon flips, UA shadow-DOM fade transitions
 * and residual control focus cannot drift between runs or translated captures.
 */
export function freezeVideos(page) {
  return runVideoAction(page, "freeze");
}

/**
 * Returns labels of `<video>` elements in view that are still playing, ended, seeking,
 * or below their required `readyState` after capture.
 */
export function activeVideosInView(page) {
  return runVideoAction(page, "active");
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
 * The page has stopped changing: warmed avatars, photos, stickers and videos shown,
 * fonts loaded, images decoded, no hub requests pending, two frames painted.
 *
 * Initials of a contact whose avatar the hub has cached, a group picture without an
 * image, any photo or sticker placeholder, or a video still decoding its first frame
 * mean "not yet": every photo, sticker and video the scenes show is available. The UI
 * only fetches what is on screen (an IntersectionObserver), so what a collapsed pane
 * hides, or what scrolled out of view, is not waited for.
 *
 * A placeholder can first appear during the final frames, when a response that was in
 * flight (a sticker pack list) is shown, and its own request starts a frame or more
 * later. So the checks run again until those frames show no placeholder.
 */
export async function settle(page, requests, avatarInitials) {
  for (let pass = 1; ; pass++) {
    await settleOnce(page, requests, avatarInitials);
    if (!(await picturesPendingInView(page, avatarInitials)) && !(await stickerPlaceholdersInView(page)) && !(await videosPendingInView(page))) return;
    if (pass === SETTLE_PASSES) throw new Error(`The page still showed new placeholders after settling ${SETTLE_PASSES} times`);
  }
}

async function settleOnce(page, requests, avatarInitials) {
  await expect.poll(() => picturesPendingInView(page, avatarInitials), { message: "pictures or placeholders in view still loading" }).toBe(0);
  await expect.poll(() => stickerPlaceholdersInView(page), { message: "stickers in view still loading; a scene shows only stickers that load" }).toBe(0);
  await expect.poll(() => videosPendingInView(page), { message: "videos in view still decoding first frame" }).toBe(0);
  await page.evaluate(() => document.fonts.ready);
  await page.evaluate(() => Promise.all([...document.images].map((image) => image.decode().catch(() => {}))));
  await requests.idle();
  await page.evaluate(() => new Promise((done) => requestAnimationFrame(() => requestAnimationFrame(done))));
  await requests.idle();
}
