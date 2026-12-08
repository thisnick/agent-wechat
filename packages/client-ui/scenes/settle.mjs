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
 * How many sticker placeholders are in view. A sticker (`StickerImage`) shows a
 * placeholder until its image arrives, and asks the hub for it only once an
 * IntersectionObserver reports it in view, a frame or more after it appears. This
 * uses an IntersectionObserver too, so a sticker clipped by its scrolled grid, which
 * never loads, isn't counted.
 */
function stickerPlaceholdersInView(page) {
  return page.evaluate(
    () =>
      new Promise((resolve) => {
        const placeholders = [...document.querySelectorAll(".sticker-unloaded")];
        if (!placeholders.length) return resolve(0);
        const inView = new Map();
        const observer = new IntersectionObserver((entries) => {
          for (const entry of entries) inView.set(entry.target, entry.isIntersecting);
          if (inView.size < placeholders.length) return;
          observer.disconnect();
          resolve([...inView.values()].filter(Boolean).length);
        });
        for (const placeholder of placeholders) observer.observe(placeholder);
      }),
  );
}

/**
 * The page has stopped changing: warmed avatars, photos and stickers shown, fonts
 * loaded, images decoded, no hub requests pending, two frames painted.
 *
 * An avatar shows initials until its image arrives, a group's own picture an icon,
 * a photo a spinner or placeholder and a sticker a placeholder, so initials of a
 * contact whose avatar the hub has cached, a group picture without an image, or any
 * spinner or placeholder (every photo and sticker the scenes show is available too)
 * mean "not yet". The UI only fetches what is on screen (an IntersectionObserver), so
 * what a collapsed pane hides, or what scrolled out of view, is not waited for.
 *
 * A sticker's placeholder can first appear during the final frames, when a response
 * that was in flight (a sticker pack list) is shown, and its own request starts a frame
 * or more later. So the checks run again until those frames show no placeholder.
 */
export async function settle(page, requests, avatarInitials) {
  do {
    await settleOnce(page, requests, avatarInitials);
  } while (await stickerPlaceholdersInView(page));
}

async function settleOnce(page, requests, avatarInitials) {
  await page.waitForFunction((initials) => {
    const onScreen = (element) => {
      const box = element.getBoundingClientRect();
      return box.width > 0 && box.height > 0 && box.bottom > 0 && box.right > 0 && box.top < innerHeight && box.left < innerWidth;
    };
    const avatarPending = [...document.querySelectorAll(".avatar")].some(
      (avatar) => initials.includes(avatar.textContent.trim()) && !avatar.querySelector("img") && onScreen(avatar),
    );
    // A group's own picture shows an icon, not initials, until it arrives.
    const roomPending = [...document.querySelectorAll(".group-avatar:not(.has-members)")].some((avatar) => !avatar.querySelector("img") && onScreen(avatar));
    const photoPending = [...document.querySelectorAll(".media-spinner, .media-placeholder")].some(onScreen);
    return !avatarPending && !roomPending && !photoPending;
  }, avatarInitials);
  await expect.poll(() => stickerPlaceholdersInView(page), { message: "stickers still loading" }).toBe(0);
  await page.evaluate(() => document.fonts.ready);
  await page.evaluate(() => Promise.all([...document.images].map((image) => image.decode().catch(() => {}))));
  await requests.idle();
  await page.evaluate(() => new Promise((done) => requestAnimationFrame(() => requestAnimationFrame(done))));
  await requests.idle();
}
