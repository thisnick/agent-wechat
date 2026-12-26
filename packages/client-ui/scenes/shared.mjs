import { dirname, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { ACCOUNT } from "./accounts.mjs";
import { evaluateLightboxIssues, measureLightboxElement } from "./invariants.mjs";

/** The UI build the scenes serve, which global-setup.mjs writes before they run (gitignored). */
export const uiBundle = resolve(dirname(fileURLToPath(import.meta.url)), "../.scenes/ui");

/** Desktop, phone and compact phone sizes for visual review. */
export const viewports = {
  desktop: { width: 1280, height: 800 },
  narrow: { width: 390, height: 844 },
  compact: { width: 320, height: 700 },
};

/**
 * The browser clock for every scene, a quarter of an hour after the simulator's
 * fixed start (1700000000, 2023-11-14T22:13:20Z). Messages are stamped from the
 * simulator clock, so this makes "today" the day they were sent.
 */
export const FIXED_TIME = "2023-11-14T22:30:00Z";

/**
 * Signs in the account and creates the conversations most scenes show. Returns the identifiers scenes need.
 * Built once per worker; each scene gets its own copy (seed.mjs `snapshot`).
 */
export function standardWorld(sim) {
  return sim.snapshot("standard", seedStandardWorld);
}

async function seedStandardWorld(sim) {
  await sim.addAccount(ACCOUNT);
  await sim.signIn(ACCOUNT);
  await sim.warmAvatars(["sim_mei", "sim_daniel"], ["MC", "DP"]);
  await sim.advance(120);
  await sim.inbound("sim_mei", "Are we still on for lunch tomorrow?");
  await sim.advance(45);
  await sim.inbound("sim_mei", "Yes, noon works. Where should we meet?", { self: true });
  await sim.advance(30);
  await sim.inbound("sim_mei", "I booked the place near the station");
  await sim.advance(20);
  await sim.media("sim_mei", "image");
  await sim.settled("sim_mei", 5);
  await sim.warmPhotos("sim_mei");
  await sim.advance(240);
  await sim.inbound("sim_daniel", "The draft is ready for review");
  await sim.advance(15);
  await sim.inbound("sim_daniel", "I left a few comments in the doc");
  await sim.settled("sim_daniel", 2);
  const group = await sim.createGroup("Weekend trip", ["sim_mei", "sim_daniel"]);
  // The group's own picture, which screens without its member list show (the call header).
  await sim.warmAvatars([group], []);
  await sim.advance(60);
  await sim.inbound(group, "Who is driving on Saturday?", { sender: "sim_mei" });
  await sim.advance(25);
  await sim.inbound(group, "I can take my car, it fits four", { sender: "sim_daniel" });
  await sim.advance(40);
  await sim.media(group, "image", { sender: "sim_mei" });
  await sim.settled(group, 4);
  await sim.warmPhotos(group);
  const mei = await sim.messages("sim_mei");
  return {
    mei: "sim_mei",
    daniel: "sim_daniel",
    group,
    booked: mei.find((message) => message.body === "I booked the place near the station").id,
    photo: mei.find((message) => message.type === 3).id,
  };
}

/** A row of the chat or contact list, found by the conversation's name rather than its preview text. */
export const row = (page, name) => page.locator(".chat-row").filter({ has: page.getByText(name, { exact: true }) });

/** Asserts that the newest chat is read when it is open beside the list, and still unread when a narrow window shows only the list. */
export async function expectNewestChatReadOnScreen({ page, expect }) {
  const narrow = (page.viewportSize()?.width ?? 1280) <= 720;
  await expect(row(page, "Weekend trip").locator(".count")).toHaveCount(narrow ? 1 : 0);
}

/** Asserts that a 1:1 chat header keeps its actions right-aligned without overlapping the identity button, and optionally checks avatar size. */
export async function expectDirectHeaderLayout(page, expect, expectedAvatarWidth) {
  const layout = await page.evaluate(() => {
    const header = document.querySelector(".chat-header");
    const actions = header?.querySelector(".header-actions");
    const identity = header?.querySelector(".chat-header-identity");
    const wrapper = identity?.querySelector(".conversation-avatar");
    const avatar = wrapper?.querySelector(".avatar");
    if (!header || !actions || !identity || !wrapper || !avatar) return null;
    const headerRect = header.getBoundingClientRect();
    const actionsRect = actions.getBoundingClientRect();
    const identityRect = identity.getBoundingClientRect();
    const paddingRight = Number.parseFloat(getComputedStyle(header).paddingRight) || 0;
    return {
      rightOffset: Math.abs(headerRect.right - paddingRight - actionsRect.right),
      actionsLeft: actionsRect.left,
      identityRight: identityRect.right,
      wrapperWidth: Math.round(wrapper.getBoundingClientRect().width),
      avatarWidth: Math.round(avatar.getBoundingClientRect().width),
    };
  });
  expect(layout).not.toBeNull();
  expect(layout.rightOffset).toBeLessThanOrEqual(2);
  expect(layout.actionsLeft).toBeGreaterThanOrEqual(layout.identityRight - 1);
  if (expectedAvatarWidth !== undefined) {
    expect(layout.wrapperWidth).toBe(expectedAvatarWidth);
    expect(layout.avatarWidth).toBe(expectedAvatarWidth);
  }
}

/**
 * Asserts the layout invariants of a settled `MediaLightbox` at 100% zoom:
 * - media is centered horizontally and vertically within `.photo-viewer-body`
 * - media sits below `.photo-viewer-head`, above `.photo-thumbnails` (when shown),
 *   and between `.photo-previous` / `.photo-next` (when arrows are visible)
 * - for image stages, `react-zoom-pan-pinch`'s wrapper (`.photo-stage.react-transform-wrapper`)
 *   has zero padding and border so `wrapper.clientWidth === content.offsetWidth` and
 *   `centerOnInit` / `resetTransform` never double-shift the image.
 */
export async function assertLightboxCentered(lightbox, media, expect) {
  const mediaBox = await media.boundingBox();
  expect(mediaBox).not.toBeNull();
  expect(mediaBox.width).toBeGreaterThan(200);
  const metrics = await lightbox.evaluate(measureLightboxElement);
  expect(metrics).not.toBeNull();
  const issues = evaluateLightboxIssues({
    ...metrics,
    media: {
      x: mediaBox.x,
      y: mediaBox.y,
      width: mediaBox.width,
      height: mediaBox.height,
      right: mediaBox.x + mediaBox.width,
      bottom: mediaBox.y + mediaBox.height,
    },
  });
  expect(issues, "lightbox layout invariants").toEqual([]);
}

/**
 * Verifies that an autoplay `<video>` decoded a real frame and started playback before
 * `capture.spec.mjs` freezes it on its initial frame for deterministic screenshots.
 */
export async function expectVideoStarted(video, expect) {
  await expect(video).toBeVisible();
  await expect(video).toHaveAttribute("src", /^(blob:|https?:\/\/|\/)/);
  await expect
    .poll(() =>
      video.evaluate((element) => ({
        ready: element.readyState >= HTMLMediaElement.HAVE_CURRENT_DATA && element.videoWidth > 0 && element.videoHeight > 0,
        started: !element.paused || element.ended || element.played.length > 0,
        error: element.error?.code ?? null,
      })),
    )
    .toEqual({ ready: true, started: true, error: null });
}
