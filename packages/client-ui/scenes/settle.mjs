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
            ...document.querySelectorAll(".media-spinner, .media-placeholder, .media-frame.is-loading, .media-frame-spinner"),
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
 * How many `<video>` elements in view with a media source are still loading their
 * initial visual frame (`readyState < HAVE_CURRENT_DATA`, or `HAVE_METADATA` for a
 * paused non-autoplay `preload="metadata"` video covered by a poster). Errored videos
 * and intentionally idle `preload="none"` videos are skipped. Uses an
 * IntersectionObserver so off-screen videos do not block settling.
 */
function videosPendingInView(page) {
  return page.evaluate(
    () =>
      new Promise((resolve) => {
        const candidates = [...document.querySelectorAll("video")].filter((video) => {
          if ((!video.currentSrc && !video.src && !video.srcObject) || video.error) return false;
          if (!video.srcObject && video.preload === "none" && video.paused && !video.autoplay && video.readyState === 0) return false;
          const requiredReadyState =
            !video.srcObject && video.paused && !video.autoplay && video.poster && video.preload === "metadata"
              ? HTMLMediaElement.HAVE_METADATA
              : HTMLMediaElement.HAVE_CURRENT_DATA;
          return video.readyState < requiredReadyState;
        });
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
        requestAnimationFrame(() =>
          requestAnimationFrame(() => {
            if (!candidates.some((element) => element.isConnected)) finish(0);
          }),
        );
      }),
  );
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
