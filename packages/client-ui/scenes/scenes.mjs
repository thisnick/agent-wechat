// The scenes the visual review captures: a name, the simulator data it needs, the
// route it opens and what to wait for. Plain data and functions with no browser
// dependency, so scenes/check.mjs can validate them without Playwright.
//
// A scene opens `route` (a name from routeTable) with the parameters `target`
// returns, once `setup` has seeded the simulator. `ready` waits for the screen to be
// complete using roles and text; `actions` reaches states no address expresses.
// Screenshots are named `<scene>@<viewport>`, which is how the visual review matches
// them to main's, so renaming a scene or a viewport shows up as removed plus added. Each
// scene is also captured in every translation at desktop size (its first viewport if it
// has no desktop one) as `<scene>@<viewport>@<language>` (see capture.spec.mjs);
// `ready` and `actions` stay in English.
//
// `coveredBy: "<scene>"` marks a scene that takes no screenshot because the named
// scene's screenshot already shows its screen: the same layout and components,
// differing at most in values its own checks assert (a switch state, a name, one more
// item in a list). It still runs its setup, actions and checks. Use it for a scene that
// exists to check behavior, such as a retry or a sync, never for one whose point is how
// a state looks.
import { ACCOUNT, SPARE } from "./accounts.mjs";
import {
  CRASHED_HUB_SETTINGS,
  LEFTOVER_HUB_SETTINGS,
  OFFICIAL_CONFLICT_HUB_SETTINGS,
  STOPPED_HUB_SETTINGS,
  desktopBridge,
} from "./desktop.mjs";
import { readFile } from "node:fs/promises";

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

/** Signs in the account and creates the conversations most scenes show. Returns the identifiers scenes need. */
export async function standardWorld(sim) {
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

/** Real media from the docs gallery, staged through the composer's own file input. */
const composerFiles = {
  "afternoon-walk.jpg": "image/jpeg",
  "afternoon-walk.mp4": "video/mp4",
  "launch-notes.txt": "text/plain",
};
async function stageComposerFiles(page, names) {
  await page.locator("input.attachment-input").setInputFiles(await Promise.all(names.map(async (name) => ({
    name,
    mimeType: composerFiles[name],
    buffer: await readFile(new URL(`../../../docs/demo/gallery/fixtures/media/${name}`, import.meta.url)),
  }))));
}

/**
 * Holds each send at a chosen state, in order, without passing it to the simulator,
 * which finishes every send at once.
 */
async function holdSends(page, states) {
  const sends = [];
  const reply = (id) => {
    const { media, state } = sends[Number(id)];
    const common = { id, accountId: ACCOUNT.id, createdAt: "1700000900" };
    return media
      ? {
          ...common, kind: "send", state: "running", phase: "uploading", attempts: 1, cancelRequested: false,
          retryable: false, reason: null, assetId: null, sourceId: null, threadId: null, serverMessageId: null,
          completedBytes: 0, totalBytes: null, result: {}, updatedAt: "1700000900", ...state,
        }
      : { ...common, destination: "sim_mei", state: "queued", clientId: "1", serverId: null, errorCode: null, ...state };
  };
  await page.route(/\/v1\/accounts\/[^/]+\/sends$/, (route) => {
    if (route.request().method() !== "POST") return route.continue();
    sends.push({ media: "kind" in route.request().postDataJSON(), state: states.shift() ?? {} });
    return route.fulfill({ status: 202, json: reply(String(sends.length - 1)) });
  });
  await page.route(/\/v1\/accounts\/[^/]+\/(jobs|sends)\/\d+$/, (route) =>
    route.fulfill({ json: reply(new URL(route.request().url()).pathname.split("/").at(-1)) }));
}
async function sendComposerFile(page, expect, name) {
  const before = await page.locator("[data-media-state]").count();
  await stageComposerFiles(page, [name]);
  await page.locator("button.send-btn").click();
  await expect(page.locator("[data-media-state]")).toHaveCount(before + 1);
}
async function sendComposerText(page, expect, text) {
  await page.getByRole("textbox", { name: "Message" }).fill(text);
  await page.locator("button.send-btn").click();
  await expect(page.locator("[data-send-state]").filter({ hasText: text })).toBeVisible();
}

/** A row of the chat or contact list, found by the conversation's name rather than its preview text. */
const row = (page, name) => page.locator(".chat-row").filter({ has: page.getByText(name, { exact: true }) });
/**
 * The sign-in code is random on every run; the countdown beside it is not. Masks
 * select by class, not text, so they also apply to the translated captures.
 */
const qr = (page) => [page.locator("img.login-qr")];
/** The hub address includes the port the scenes server happened to get. */
const hubAddress = (page) => [page.locator("#hub-address")];

// Synthetic request conversations for visual review; never contact the live service.
const requestSceneRows = [
  { id: "fr_scene_casey", peerId: "sim_casey", displayName: "Casey Morgan", direction: "incoming", message: "Hello, we met at the book club.", updatedAt: 1700000800, version: "scene-incoming-v1", isContact: false, actionable: true, attention: true, state: "request_received", history: [{ serverId: "123", message: "Hello, we met at the book club.", createdAt: 1700000800, direction: "incoming" }] },
  { id: "fr_scene_jordan", peerId: "sim_jordan", displayName: "Jordan Lee", direction: "outgoing", message: "Let's keep in touch.", updatedAt: 1700000700, version: "scene-outgoing-v1", isContact: false, actionable: false, attention: false, state: "request_sent", history: [{ serverId: "0", message: "Let's keep in touch.", createdAt: 1700000700, direction: "outgoing" }] },
];
async function prepareContactScenes({ page }) {
  await page.route("**/v1/accounts/*/contact-requests*", route => route.request().method() === "GET" ? route.fulfill({ json: { items: requestSceneRows, nextCursor: null, pendingIncomingCount: 1, sourceGeneration: "scene", coverage: {}, asOfEventCursor: "0" } }) : route.continue());
  await page.route("**/v1/accounts/*/search/contacts", route => route.fulfill({ json: { displayName: "avery.example", recipientRef: "scene-only-reference", expiresAt: 1700001400, source: "wechat", request: null, contactId: null } }));
}

export const scenes = [
  {
    name: "login-qr",
    route: "login",
    description: "Sign-in screen of an account that is not signed in, showing the QR code to scan.",
    viewports: ["desktop", "narrow"],
    setup: async (sim) => {
      await sim.addAccount(SPARE);
      return {};
    },
    target: () => ({ account: SPARE.id }),
    ready: async ({ page, expect }) => {
      await expect(page.getByRole("heading", { name: "Sign in to WeChat" })).toBeVisible();
      await expect(page.getByRole("img", { name: /sign-in QR code/ })).toBeVisible();
    },
    mask: qr,
  },
  {
    name: "login-saved-failed",
    route: "login",
    description: "Sign-in screen after the saved sign-in failed, offering Try again and a QR code for the same account.",
    viewports: ["desktop", "narrow"],
    setup: async (sim) => {
      // An account that signed in before, signed out on the hub only, whose
      // saved sign-in the simulator now refuses with a synthetic code.
      await sim.addAccount(SPARE);
      await sim.signIn(SPARE);
      await sim.signOutLocally(SPARE);
      await sim.refuseSavedLogin(SPARE, -999);
      return {};
    },
    target: () => ({ account: SPARE.id }),
    ready: async ({ page, expect }) => {
      await expect(page.getByRole("heading", { name: "Sign-in could not finish" })).toBeVisible();
      await expect(page.getByRole("button", { name: "Sign in with a QR code instead" })).toBeVisible();
      await expect(page.getByText("Details: login_failed · saved_device_login · -999")).toBeVisible();
    },
  },
  {
    name: "login-signed-out-waits",
    route: "chats",
    description: "An account signed out while its chats were open: the sign-in screen waits for a choice instead of signing in on its own.",
    viewports: ["desktop", "narrow"],
    setup: async (sim) => {
      await sim.addAccount(SPARE);
      await sim.signIn(SPARE);
      await sim.signOutLocally(SPARE);
      return {};
    },
    target: () => ({ account: SPARE.id }),
    prepare: async ({ page }) => {
      // Waiting means sending nothing. A sign-in request would fail here, and the
      // screen would leave the waiting state, so `ready` would not pass.
      await page.route(`**/v1/accounts/${SPARE.id}/auth/login`, (route) => route.abort());
    },
    ready: async ({ page, expect }) => {
      await expect(page.getByText("This app won't sign in again on its own.", { exact: false })).toBeVisible();
      await expect(page.getByRole("button", { name: "Sign in", exact: true })).toBeVisible();
      await expect(page.getByRole("button", { name: "Sign in with a QR code instead" })).toBeVisible();
    },
  },
  {
    name: "login-account-busy",
    route: "login",
    description: "Sign-in screen while the hub reports the account busy, waiting to try again instead of showing an error.",
    viewports: ["desktop", "narrow"],
    setup: async (sim) => {
      await sim.addAccount(SPARE);
      return {};
    },
    target: () => ({ account: SPARE.id }),
    prepare: async ({ page }) => {
      // The hub refuses a sign-in while other work holds the account, such as the
      // first sync after a sign-in; that window can't be held open on demand.
      await page.route(`**/v1/accounts/${SPARE.id}/auth/login`, (route) =>
        route.fulfill({ status: 409, json: { error: { code: "operation_in_progress", retryable: false } } }));
    },
    ready: async ({ page, expect }) => {
      await expect(page.getByText("This account is still finishing other work. Trying again in a moment…")).toBeVisible();
      await expect(page.getByRole("button", { name: "Try again" })).toHaveCount(0);
    },
  },
  {
    name: "account-list",
    route: "accounts",
    description: "The accounts on a hub: one signed in and one that still needs a QR code.",
    viewports: ["desktop", "narrow"],
    setup: async (sim) => {
      await sim.addAccount(ACCOUNT);
      await sim.signIn(ACCOUNT);
      await sim.addAccount(SPARE);
      return {};
    },
    target: () => ({}),
    ready: async ({ page, expect }) => {
      await expect(page.getByRole("heading", { name: "Choose an account" })).toBeVisible();
      await expect(page.getByText(SPARE.alias)).toBeVisible();
      await expect(page.getByText("Open chats")).toBeVisible();
    },
  },
  {
    name: "chat-list",
    route: "chats",
    description: "The full inbox with category and conversation unread counts and the newest conversation open beside it.",
    viewports: ["desktop", "narrow"],
    setup: standardWorld,
    target: () => ({ account: ACCOUNT.id }),
    ready: async ({ page, expect }) => {
      for (const name of ["Mei Chen", "Daniel Park", "Weekend trip"]) await expect(row(page, name)).toBeVisible();
      await expect(page.getByRole("button", { name: /^DMs.*6 unread$/ })).toBeVisible();
    },
  },
  {
    name: "chat-filters",
    route: "chats",
    description: "The conversation filter bar with All pinned beside the scrolling categories and unread badges for categories with new messages.",
    viewports: ["desktop", "compact"],
    setup: standardWorld,
    target: () => ({ account: ACCOUNT.id }),
    prepare: async ({ page }) => {
      // The simulator has no official or service accounts. Add those rows at the
      // thread-list boundary while keeping the simulator's DM and group rows.
      await page.route(/\/threads(?:\?.*)?$/, async (route) => {
        const response = await route.fetch();
        if (!response.ok()) return route.fulfill({ response });
        const threads = await response.json();
        for (const [id, displayName, businessKind, businessType, unreadCount, text] of [
          ["gh_scene_library", "City Library", "official_account", 0, 3, "New events this weekend"],
          ["gh_scene_transit", "Metro Alerts", "service_account", 1, 12, "Your trip receipt is ready"],
        ]) {
          threads.items.push({
            id, peerId: id, accountId: ACCOUNT.id, displayName, unreadCount,
            kind: "direct", readStateVersion: "0", history: null,
            classification: { category: "business", namespace: "wechat", businessKind, businessType, openIm: null },
            lastMessage: { id: `${id}-1`, type: 1, text, senderId: id, senderName: displayName, direction: "incoming", createdAt: null },
          });
        }
        await route.fulfill({ response, json: threads });
      });
    },
    ready: async ({ page, expect }) => {
      for (const name of ["Mei Chen", "Daniel Park", "Weekend trip", "City Library", "Metro Alerts"])
        await expect(row(page, name)).toBeVisible();
    },
    actions: async ({ page, expect }) => {
      const bar = page.getByRole("group", { name: "Conversation categories" });
      const dm = bar.getByRole("button", { name: /^DMs/ });
      const group = bar.getByRole("button", { name: /^Groups/ });
      const official = bar.getByRole("button", { name: /^Official.*3 unread$/ });
      const service = bar.getByRole("button", { name: /^Service.*12 unread$/ });
      // The conversation initially open beside the list is marked read.
      const all = bar.getByRole("button", { name: "All conversations 21 unread", exact: true });
      await expect(all).toHaveAttribute("aria-pressed", "true");
      const library = row(page, "City Library");
      const metro = row(page, "Metro Alerts");
      const mei = row(page, "Mei Chen");
      const trip = row(page, "Weekend trip");

      await dm.click();
      await expect(all).toHaveAttribute("aria-pressed", "false");
      await expect(mei).toBeVisible();
      await expect(trip).toHaveCount(0);
      await expect(library).toHaveCount(0);
      await expect(metro).toHaveCount(0);
      await group.click();
      await expect(mei).toBeVisible();
      await expect(trip).toBeVisible();
      await page.reload();
      await expect(dm).toHaveAttribute("aria-pressed", "true");
      await expect(group).toHaveAttribute("aria-pressed", "true");
      await expect(trip).toBeVisible();
      await expect(library).toHaveCount(0);
      await all.click();
      await expect(dm).toHaveAttribute("aria-pressed", "false");
      await expect(group).toHaveAttribute("aria-pressed", "false");
      await expect(library).toBeVisible();
      await group.click();
      await group.click();
      await expect(all).toHaveAttribute("aria-pressed", "true");
      await expect(library).toBeVisible();
      await expect(metro).toBeVisible();

      const scroller = bar.locator(".filter-scroller");
      const right = bar.getByRole("button", { name: "Scroll categories right" });
      const left = bar.getByRole("button", { name: "Scroll categories left" });
      if (page.viewportSize().width === viewports.compact.width) {
        await expect(right).toBeHidden();
        await expect.poll(() => scroller.evaluate((el) => el.scrollWidth - el.clientWidth)).toBeGreaterThan(0);
      } else {
        await page.setViewportSize({ ...viewports.desktop, width: 1100 });
        await expect(left).toBeHidden();
        await right.click();
        await expect(right).toBeHidden();
        await expect(left).toBeVisible();
        await expect(service).toBeInViewport();
        await page.setViewportSize(viewports.desktop);
      }
      await official.click();
      await expect(library).toBeVisible();
      await expect(metro).toHaveCount(0);
      await expect(mei).toHaveCount(0);
      await service.click();
      await expect(metro).toBeVisible();
      await expect(library).toBeVisible();
      await page.locator(".search-trigger").click();
      const search = page.getByRole("dialog", { name: "Search everything" });
      await expect(search).toBeVisible();
      await expect(search.getByRole("button", { name: "All", exact: true })).toHaveAttribute("aria-pressed", "true");
      await page.keyboard.press("Escape");
      await expect(official).toHaveAttribute("aria-pressed", "true");
      await expect(all).toHaveAttribute("aria-pressed", "false");
      await expect(library).toBeVisible();
      await expect(metro).toBeVisible();
    },
  },
  {
    name: "direct-chat",
    route: "chat",
    description: "A direct conversation with text from both sides and a photo.",
    viewports: ["desktop", "narrow"],
    setup: standardWorld,
    target: (world) => ({ account: ACCOUNT.id, thread: world.mei }),
    ready: async ({ page, expect }) => {
      await expect(page.getByText("I booked the place near the station")).toBeVisible();
      await expect(page.getByText("Yes, noon works. Where should we meet?")).toBeVisible();
      await expect(page.locator("img.media-preview")).toHaveCount(1);
    },
  },
  ...["composer-attachments", "composer-attachments-original"].map((name) => ({
    name,
    route: "chat",
    description: name === "composer-attachments"
      ? "A photo and a video staged in the message box with previews, sizes, remove buttons and the unchecked Original choice."
      : "Original checked for a staged photo and video, with help that explains what it adds for each.",
    viewports: ["desktop", "narrow", "compact"],
    setup: standardWorld,
    target: (world) => ({ account: ACCOUNT.id, thread: world.mei }),
    ready: async ({ page, expect }) => {
      await expect(page.getByText("I booked the place near the station")).toBeVisible();
    },
    actions: async ({ page, expect }) => {
      // Attachments open once the hub's capabilities and the conversation are loaded.
      await expect(page.getByRole("button", { name: "Attach file" })).toBeEnabled();
      await stageComposerFiles(page, ["afternoon-walk.jpg", "afternoon-walk.mp4"]);
      const tray = page.getByRole("region", { name: "Staged attachments" });
      await expect(tray.getByText("2 attachments")).toBeVisible();
      await expect(tray.getByRole("img", { name: "Staged image" })).toBeVisible();
      // Settling waits for images, not videos: wait for the first frame to show.
      await expect.poll(() => tray.locator("video").evaluate((video) => video.readyState)).toBeGreaterThanOrEqual(2);
      const original = tray.getByRole("checkbox", { name: "Original media quality" });
      await expect(original).not.toBeChecked();
      if (name === "composer-attachments") return;
      await original.check();
      // Focus, not hover: the screenshot moves the pointer away, which closes a hovered tip.
      await tray.getByRole("button", { name: "About original media quality" }).focus();
      await expect(page.getByRole("tooltip")).toContainText("full resolution");
      await expect(page.getByRole("tooltip")).toContainText("unchanged video file");
    },
  })),
  {
    name: "sending",
    route: "chat",
    description: "A text, a file and a photo being sent: the bubbles look as they will once sent, with a ring and a cancel button beside each.",
    viewports: ["desktop", "narrow", "compact"],
    setup: standardWorld,
    target: (world) => ({ account: ACCOUNT.id, thread: world.mei }),
    ready: async ({ page, expect }) => {
      await expect(page.getByText("I booked the place near the station")).toBeVisible();
    },
    actions: async ({ page, expect }) => {
      await expect(page.getByRole("button", { name: "Attach file" })).toBeEnabled();
      await holdSends(page, [{}, { completedBytes: 20, totalBytes: 100 }, { completedBytes: 65, totalBytes: 100 }]);
      await sendComposerText(page, expect, "See you at seven");
      await sendComposerFile(page, expect, "launch-notes.txt");
      await sendComposerFile(page, expect, "afternoon-walk.jpg");
      await expect(page.locator(".message.own").getByRole("button", { name: "Cancel" })).toHaveCount(3);
      await expect(page.getByRole("progressbar", { name: "Sending" }).last()).toHaveAttribute("aria-valuenow", "65");
    },
  },
  {
    name: "sending-problems",
    route: "chat",
    description: "A text and a photo WeChat may have received, and a failed file, the only one that offers Retry.",
    viewports: ["desktop", "narrow", "compact"],
    setup: standardWorld,
    target: (world) => ({ account: ACCOUNT.id, thread: world.mei }),
    ready: async ({ page, expect }) => {
      await expect(page.getByText("I booked the place near the station")).toBeVisible();
    },
    actions: async ({ page, expect }) => {
      await expect(page.getByRole("button", { name: "Attach file" })).toBeEnabled();
      await holdSends(page, [{ state: "needs_review" }, { state: "failed", retryable: true }, { state: "needs_review" }]);
      await sendComposerText(page, expect, "See you at seven");
      await sendComposerFile(page, expect, "launch-notes.txt");
      await sendComposerFile(page, expect, "afternoon-walk.jpg");
      await expect(page.getByText("Check the conversation before sending again")).toHaveCount(2);
      await expect(page.getByRole("button", { name: "Retry" })).toHaveCount(1);
    },
  },
  {
    name: "group-chat",
    route: "chat",
    description: "A group conversation where each message names its sender, ending in a photo.",
    viewports: ["desktop"],
    // chat-list opens the newest conversation, this group, beside the list.
    coveredBy: "chat-list",
    setup: standardWorld,
    target: (world) => ({ account: ACCOUNT.id, thread: world.group }),
    ready: async ({ page, expect }) => {
      await expect(page.getByText("Who is driving on Saturday?")).toBeVisible();
      await expect(page.getByText("I can take my car, it fits four")).toBeVisible();
      await expect(page.locator("img.media-preview")).toHaveCount(1);
    },
  },
  {
    name: "unnamed-group-chat",
    route: "chat",
    description: "An unnamed group labeled with member names in the chat list and conversation header.",
    viewports: ["desktop", "narrow"],
    setup: async (sim) => {
      await sim.addAccount(ACCOUNT);
      await sim.signIn(ACCOUNT);
      await sim.warmAvatars(["sim_mei", "sim_daniel"], ["MC", "DP"]);
      const group = await sim.createGroup("", ["sim_mei", "sim_daniel"]);
      await sim.inbound(group, "Has everyone picked a time?", { sender: "sim_mei" });
      await sim.settled(group);
      return { group };
    },
    target: (world) => ({ account: ACCOUNT.id, thread: world.group }),
    ready: async ({ page, expect }) => {
      const title = "Group chat · Daniel Park, Mei Chen";
      await expect(page.getByRole("heading", { name: title, exact: true })).toBeVisible();
      if (page.viewportSize().width === viewports.desktop.width)
        await expect(row(page, title)).toBeVisible();
      await expect(page.locator(".workspace").getByText("Has everyone picked a time?", { exact: true })).toBeVisible();
    },
  },
  {
    name: "new-group-avatar",
    route: "chats",
    description: "A newly received group shows its room avatar while its member list is unavailable.",
    viewports: ["desktop"],
    setup: async (sim) => {
      await sim.addAccount(ACCOUNT);
      await sim.signIn(ACCOUNT);
      return {
        async receiveGroup() {
          const group = await sim.createGroup("Neighborhood group", ["sim_mei", "sim_daniel"]);
          await sim.advance(60);
          await sim.inbound(group, "See you at the park.", { sender: "sim_mei" });
          await sim.settled(group);
        },
      };
    },
    target: () => ({ account: ACCOUNT.id }),
    ready: async ({ page, expect }) => {
      await expect(row(page, "Mei Chen")).toBeVisible();
      await expect(row(page, "Neighborhood group")).toHaveCount(0);
      // Mei Chen's conversation opens beside the list and is marked read. Wait for
      // that before the group arrives, or the screenshot can catch its unread count.
      await expect(row(page, "Mei Chen").locator(".count")).toHaveCount(0);
    },
    actions: async ({ page, expect, world }) => {
      await page.route(/\/threads(?:\?.*)?$/, async (route) => {
        const response = await route.fetch();
        if (!response.ok()) return route.fulfill({ response });
        const threads = await response.json();
        // The hub can discover a room before its saved roster is available.
        for (const thread of threads.items) {
          if (thread.displayName === "Neighborhood group") thread.avatarMembers = [];
        }
        await route.fulfill({ response, json: threads });
      });
      await world.receiveGroup();
      const avatar = row(page, "Neighborhood group").locator(".group-avatar img");
      await expect(avatar).toBeVisible();
      await expect.poll(() => avatar.evaluate((image) => image.naturalWidth)).toBeGreaterThan(0);
    },
    // The simulator generates a different image color for each random room ID.
    mask: (page) => [row(page, "Neighborhood group").locator(".group-avatar img")],
  },
  {
    name: "quoted-sender-names",
    route: "chat",
    description: "Quoted replies use supplied author names, cached names for older replies, and You for own messages.",
    viewports: ["desktop", "narrow"],
    setup: standardWorld,
    target: (world) => ({ account: ACCOUNT.id, thread: world.group }),
    prepare: async ({ page }) => {
      // Synthetic API payloads exercise the browser's normal message-loading path.
      await page.route(/\/threads\/[^/]+\/messages(?:\?.*)?$/, async (route) => {
        const response = await route.fetch();
        if (!response.ok()) return route.fulfill({ response });
        const data = await response.json();
        const samples = [
          { senderId: "member@openim", senderName: "Example Member" },
          { senderId: "sim_mei" },
          { senderId: "sim_daniel", senderName: "Different supplied name", direction: "outgoing" },
        ];
        data.items = data.items.slice(0, 3).map((message, index) => ({
          ...message, type: 49, appMessageType: 57, body: `Reply ${index + 1}`,
          quote: { type: 1, state: "embedded", serverId: `9900${index}`, embeddedText: `Quoted excerpt ${index + 1}`, ...samples[index] },
        }));
        await route.fulfill({ response, json: data });
      });
    },
    ready: async ({ page, expect }) => {
      const authors = page.locator(".quote-preview > strong");
      await expect(authors).toHaveCount(3);
      for (const author of ["Example Member", "Mei Chen", "You"])
        await expect(authors.filter({ hasText: new RegExp(`^${author}$`) })).toHaveCount(1);
    },
  },
  {
    name: "message-highlight",
    route: "message",
    description: "A conversation opened at one message, which is highlighted.",
    viewports: ["desktop"],
    setup: standardWorld,
    target: (world) => ({ account: ACCOUNT.id, thread: world.mei, message: world.booked }),
    ready: async ({ page, expect }) => {
      await expect(page.locator(".message.quote-target")).toHaveCount(1);
      await expect(page.locator(".message.quote-target")).toBeInViewport();
    },
  },
  {
    name: "media-viewer",
    route: "media",
    description: "The photo viewer open over a conversation, on the photo Mei sent.",
    viewports: ["desktop", "narrow"],
    setup: standardWorld,
    target: (world) => ({ account: ACCOUNT.id, thread: world.mei, message: world.photo }),
    ready: async ({ page, expect }) => {
      const viewer = page.getByRole("dialog", { name: "Media viewer" });
      await expect(viewer).toBeVisible();
      await expect(viewer.locator("img").first()).toBeVisible();
    },
  },
  {
    name: "channels-video-cards",
    route: "chat",
    description: "Received WeChat Channels cards with their cover, play button, publisher and length.",
    viewports: ["desktop", "narrow"],
    setup: standardWorld,
    target: (world) => ({ account: ACCOUNT.id, thread: world.mei }),
    prepare: async ({ page }) => {
      // Synthetic card and media payloads exercise the normal message and preview paths.
      const cover = await readFile(new URL("./fixtures/channels-cover.jpg", import.meta.url));
      const cards = [
        { description: "Sunset from the harbour ferry, all the way across #travel", sourceName: "Harbour Walks", durationSeconds: 96 },
        { description: "A three-minute noodle recipe for busy weeknights", sourceName: "Kitchen Notes", durationSeconds: 158 },
      ];
      const ids = new Map();
      const assets = (messageId, index) => [
        { id: `channels-cover-${index}`, accountId: ACCOUNT.id, messageId, kind: "image", variant: "thumbnail", actualVariant: "thumbnail",
          state: "available", contentType: "image/jpeg", byteLength: cover.length, sha256: "c".repeat(64), filename: "link-preview",
          expiresAt: null, reason: null, retryable: false, jobId: null, autoDownloadAllowed: true,
          contentUrl: `/v1/accounts/${ACCOUNT.id}/media/channels-cover-${index}/content`, officialWriteback: "unsupported" },
        { id: `channels-video-${index}`, accountId: ACCOUNT.id, messageId, kind: "video", variant: "normal", actualVariant: null,
          state: "pending", contentType: null, byteLength: null, sha256: null, filename: "channels-video.mp4", expiresAt: null,
          reason: null, retryable: true, jobId: null, autoDownloadAllowed: false, contentUrl: null, officialWriteback: "unsupported" },
      ];
      await page.route(/\/threads\/[^/]+\/messages(?:\?.*)?$/, async (route) => {
        const response = await route.fetch();
        if (!response.ok()) return route.fulfill({ response });
        const data = await response.json();
        data.items = data.items.map((message, index) => {
          if (index >= cards.length) return message;
          const card = cards[index];
          ids.set(message.id, index);
          return { ...message, type: 49, appMessageType: 51, quote: null,
            body: `[Channels video] ${card.sourceName}: ${card.description}`,
            link: { title: null, url: null, ...card } };
        });
        await route.fulfill({ response, json: data });
      });
      await page.route(/\/media\/lookup$/, async (route) => {
        const { messageIds } = route.request().postDataJSON();
        if (!messageIds.some((id) => ids.has(id))) return route.fallback();
        const response = await route.fetch();
        const data = response.ok() ? await response.json() : { items: messageIds.map((messageId) => ({ messageId, assets: [], error: null })) };
        data.items = data.items.map((item) => ids.has(item.messageId) ? { messageId: item.messageId, assets: assets(item.messageId, ids.get(item.messageId)), error: null } : item);
        await route.fulfill({ json: data });
      });
      await page.route(/\/messages\/[^/]+\/media(?:\?.*)?$/, async (route) => {
        const messageId = decodeURIComponent(new URL(route.request().url()).pathname.split("/").at(-2));
        if (!ids.has(messageId)) return route.fallback();
        await route.fulfill({ json: { items: assets(messageId, ids.get(messageId)) } });
      });
      await page.route(/\/media\/channels-cover-\d+\/content(?:\?.*)?$/, (route) => route.fulfill({ body: cover, contentType: "image/jpeg" }));
    },
    ready: async ({ page, expect }) => {
      const cards = page.locator(".channels-video-card");
      await expect(cards).toHaveCount(2);
      await expect(page.getByText("WeChat Channels · Harbour Walks", { exact: true })).toBeVisible();
      await expect(page.getByText("WeChat Channels · Kitchen Notes", { exact: true })).toBeVisible();
      await expect(cards.locator(".shared-link-duration")).toHaveText(["2:38", "1:36"]);
      await expect(cards.locator(".shared-link-art img")).toHaveCount(2);
    },
  },
  {
    name: "chat-info",
    route: "info",
    description: "Details of a group conversation with its pin, mute and group settings.",
    viewports: ["desktop", "narrow"],
    setup: standardWorld,
    target: (world) => ({ account: ACCOUNT.id, thread: world.group }),
    ready: async ({ page, expect }) => {
      await expect(page.getByRole("complementary", { name: "Conversation details" })).toBeVisible();
      await expect(page.getByText("Group settings")).toBeVisible();
      await expect(page.getByRole("button", { name: "Details for Mei Chen", exact: true })).toBeVisible();
    },
    // The conversation ID of a group is random.
    mask: (page) => [page.locator(".peer-id")],
  },
  {
    name: "group-add-members",
    route: "info",
    description: "Add members dialog in group settings listing only saved contacts not already in the group.",
    viewports: ["desktop", "narrow"],
    setup: standardWorld,
    target: (world) => ({ account: ACCOUNT.id, thread: world.group }),
    prepare: async ({ page }) => {
      await page.route(/\/v1\/accounts\/[^/]+\/contacts(?:\?.*)?$/, async (route) => {
        const response = await route.fetch();
        if (!response.ok()) return route.fulfill({ response });
        const payload = await response.json();
        const extra = [
          { id: "sim_sara", username: "sim_sara", displayName: "Sara Lin", nickname: "Sara Lin", remark: null, alias: "sara.lin", relation: "friend" },
          { id: "sim_outsider", username: "sim_outsider", displayName: "Jordan Outsider", nickname: "Jordan Outsider", remark: null, alias: null, relation: "non_contact" },
          { id: "sim_history", username: "sim_history", displayName: "Taylor History", nickname: "Taylor History", remark: null, alias: null, relation: "unknown" },
          { id: "gh_scene_news", username: "gh_scene_news", displayName: "Daily Digest", nickname: "Daily Digest", remark: null, alias: null, relation: "friend", classification: { category: "business", namespace: "wechat", businessKind: "official_account", businessType: 0, openIm: null } },
          { id: "work@openim", username: "work@openim", displayName: "Work Peer", nickname: "Work Peer", remark: null, alias: null, relation: "friend", classification: { category: "openim", namespace: "openim", businessKind: null, businessType: null, openIm: null } },
        ];
        payload.items = [...(payload.items ?? []), ...extra];
        await route.fulfill({ response, json: payload });
      });
    },
    ready: async ({ page, expect }) => {
      await expect(page.getByRole("complementary", { name: "Conversation details" })).toBeVisible();
      await expect(page.getByRole("button", { name: "Details for Mei Chen", exact: true })).toBeVisible();
    },
    actions: async ({ page, expect }) => {
      const details = page.getByRole("complementary", { name: "Conversation details" });
      const add = details.getByRole("button", { name: "Add", exact: true });
      await expect(add).toBeEnabled();
      await details.evaluate((el) => { el.scrollTop = el.scrollHeight; });
      expect(await details.evaluate((el) => {
        const peer = el.querySelector(".peer-id");
        return Boolean(peer && peer.getBoundingClientRect().bottom <= el.getBoundingClientRect().top);
      })).toBe(true);
      await add.click();
      const dialog = page.getByRole("dialog", { name: "Add members" });
      await expect(dialog).toBeVisible();
      await expect(dialog.getByLabel("Select Sara Lin")).toBeVisible();
      for (const excluded of ["Jordan Outsider", "Taylor History", "Daily Digest", "Work Peer", "Mei Chen", "Daniel Park"]) {
        await expect(dialog.getByText(excluded, { exact: true })).toHaveCount(0);
      }
      const search = dialog.getByRole("textbox", { name: "Find group contacts" });
      await search.fill("sara.lin");
      await expect(dialog.getByLabel("Select Sara Lin")).toBeVisible();
      await search.fill("");
    },
  },
  {
    name: "group-member-card",
    route: "info",
    description: "Group member rows open the shared contact card for saved friends, uncached members and actionable requests.",
    viewports: ["desktop"],
    setup: standardWorld,
    target: (world) => ({ account: ACCOUNT.id, thread: world.group }),
    prepare: async ({ page }) => {
      const staleAlexRequest = { id: "fr_scene_alex", peerId: "sim_alex", displayName: "Alex Rivera", direction: "incoming", message: "Old expired request.", updatedAt: 1700000100, version: "scene-stale-v1", isContact: false, actionable: false, attention: false, state: "request_received", history: [{ serverId: "120", message: "Old expired request.", createdAt: 1700000100, direction: "incoming" }] };
      const freshAlexRequest = { id: "fr_scene_alex_fresh", peerId: "sim_alex", displayName: "Alex Rivera", direction: "incoming", message: "New request from group.", updatedAt: 1700001500, version: "scene-fresh-v1", isContact: false, actionable: true, attention: true, state: "request_received", history: [{ serverId: "125", message: "New request from group.", createdAt: 1700001500, direction: "incoming" }] };
      const allRequests = [...requestSceneRows, staleAlexRequest];
      await page.route("**/v1/accounts/*/contact-requests*", route => route.request().method() === "GET" ? route.fulfill({ json: { items: allRequests, nextCursor: null, pendingIncomingCount: 1, sourceGeneration: "scene", coverage: {}, asOfEventCursor: "0" } }) : route.continue());
      const searchQueries = [];
      await page.route("**/v1/accounts/*/search/contacts", route => {
        const body = route.request().postDataJSON();
        const attempt = searchQueries.push(body?.query);
        if (attempt === 1) {
          // Stale non-actionable request with no recipientRef keeps the requestUnavailable error.
          return route.fulfill({ json: { displayName: body?.query ?? "alex.rivera", recipientRef: null, expiresAt: null, source: "wechat", request: staleAlexRequest, contactId: null } });
        }
        if (attempt === 2) {
          // Newly arrived actionable request opens request review with Accept request.
          return route.fulfill({ json: { displayName: body?.query ?? "alex.rivera", recipientRef: null, expiresAt: null, source: "wechat", request: freshAlexRequest, contactId: null } });
        }
        // Stale non-actionable request with a fresh recipientRef opens discovery so the user can send a new request.
        return route.fulfill({ json: { displayName: body?.query ?? "alex.rivera", recipientRef: "scene-alex-ref", expiresAt: 1700001400, source: "wechat", request: staleAlexRequest, contactId: null } });
      });
      // sim_alex is intentionally absent from /contacts to verify the member-metadata fallback (savedContact === undefined).
      const extraMembers = [
        { id: "sim_alex", username: "sim_alex", displayName: "Alex Rivera", roomDisplayName: "Alex (guest)", nickname: "Alex Rivera", alias: "alex.rivera", mentionName: "Alex (guest)" },
        { id: "sim_casey", username: "sim_casey", displayName: "Casey Morgan", roomDisplayName: null, nickname: "Casey Morgan", alias: null, mentionName: "Casey Morgan" },
      ];
      await page.route(/\/v1\/accounts\/[^/]+\/groups\/[^/]+\/members(?:\?.*)?$/, async (route) => {
        const response = await route.fetch();
        if (!response.ok()) return route.fulfill({ response });
        const payload = await response.json();
        payload.items = [...(payload.items ?? []), ...extraMembers];
        await route.fulfill({ response, json: payload });
      });
      page._sceneSearchQueries = searchQueries;
    },
    ready: async ({ page, expect }) => {
      await expect(page.getByRole("complementary", { name: "Conversation details" })).toBeVisible();
      await expect(page.getByRole("button", { name: "Details for Mei Chen", exact: true })).toBeVisible();
      await expect(page.getByRole("button", { name: "Details for Alex (guest)", exact: true })).toBeVisible();
      await expect(page.getByRole("button", { name: "Details for Casey Morgan", exact: true })).toBeVisible();
    },
    actions: async ({ page, expect }) => {
      const details = page.getByRole("complementary", { name: "Conversation details" });
      await expect(details.getByRole("button", { name: "Add", exact: true })).toBeEnabled();
      await expect(details.locator("button.member-button").filter({ hasText: "(you)" })).toHaveCount(0);

      // Uncached non-friend member with a stale non-actionable request opens the contact card with member metadata.
      await details.getByRole("button", { name: "Details for Alex (guest)", exact: true }).click();
      const card = page.getByRole("dialog", { name: "Contact details" });
      await expect(card).toBeVisible();
      await expect(card.getByRole("heading", { name: "Alex Rivera", exact: true })).toBeVisible();
      await expect(card.getByText("WeChat ID: alex.rivera", { exact: true })).toBeVisible();
      await expect(card.locator(".contact-detail-identity p")).toHaveCount(1);
      await expect(card.getByRole("button", { name: "Message", exact: true })).toHaveCount(0);
      await expect(card.getByRole("button", { name: "Share card…", exact: true })).toHaveCount(0);
      await expect(card.getByRole("button", { name: "Add contact", exact: true })).toBeVisible();
      await expect(card.getByRole("radio")).toHaveCount(0);
      // 1) Stale request without recipientRef stays on the card and shows requestUnavailable.
      await card.getByRole("button", { name: "Add contact", exact: true }).click();
      await expect(card.getByText("This result has no friend-request reference. Search again to try adding this person.")).toBeVisible();
      // 2) Newly arrived actionable request switches to request review.
      await card.getByRole("button", { name: "Add contact", exact: true }).click();
      await expect(card.locator(".contact-latest-request")).toContainText("New request from group.");
      await expect(card.getByRole("button", { name: "Accept request", exact: true })).toBeVisible();
      await card.getByRole("button", { name: "Close", exact: true }).click();
      await expect(card).toHaveCount(0);
      // 3) Stale request with recipientRef opens discovery to send a request.
      await details.getByRole("button", { name: "Details for Alex (guest)", exact: true }).click();
      await expect(card).toBeVisible();
      await card.getByRole("button", { name: "Add contact", exact: true }).click();
      await expect(card.getByRole("textbox", { name: "Friend request message" })).toBeVisible();
      await expect(card.getByRole("button", { name: "Send request", exact: true })).toBeDisabled();
      expect(page._sceneSearchQueries).toEqual(["alex.rivera", "alex.rivera", "alex.rivera"]);
      await card.getByRole("button", { name: "Close", exact: true }).click();
      await expect(card).toHaveCount(0);

      // Non-friend member with an actionable incoming request opens the request review card.
      await details.getByRole("button", { name: "Details for Casey Morgan", exact: true }).click();
      await expect(card).toBeVisible();
      await expect(card.locator(".contact-latest-request")).toContainText("Hello, we met at the book club.");
      await expect(card.getByRole("button", { name: "Accept request", exact: true })).toBeVisible();
      await card.getByRole("button", { name: "Close", exact: true }).click();
      await expect(card).toHaveCount(0);

      // Saved friend member opens the full friend card and Message closes the details panel.
      await details.getByRole("button", { name: "Details for Mei Chen", exact: true }).click();
      await expect(card).toBeVisible();
      await expect(card.getByRole("heading", { name: "Mei Chen", exact: true })).toBeVisible();
      await expect(card.getByText("Contact", { exact: true })).toBeVisible();
      await expect(card.getByRole("textbox", { name: "Remark" })).toBeVisible();
      await expect(card.getByRole("switch", { name: "Hide Their Posts", exact: true })).toBeVisible();
      await card.getByRole("button", { name: "Message", exact: true }).click();
      await expect(card).toHaveCount(0);
      await expect(page.getByRole("heading", { name: "Mei Chen", exact: true })).toBeVisible();
      await expect(page.getByRole("complementary", { name: "Conversation details" })).toHaveCount(0);

      await page.goBack();
      await expect(details.getByRole("button", { name: "Add", exact: true })).toBeEnabled();
      await expect(details.getByRole("button", { name: "Details for Mei Chen", exact: true })).toBeVisible();
      await details.evaluate((el) => { el.scrollTop = el.scrollHeight; });
      expect(await details.evaluate((el) => {
        const peer = el.querySelector(".peer-id");
        return Boolean(peer && peer.getBoundingClientRect().bottom <= el.getBoundingClientRect().top);
      })).toBe(true);
      await details.getByRole("button", { name: "Details for Mei Chen", exact: true }).click();
      await expect(card).toBeVisible();
      await expect(card.getByRole("textbox", { name: "Remark" })).toBeVisible();
    },
  },
  {
    name: "group-avatar-card",
    route: "chat",
    description: "Clicking a sender's avatar in a group chat opens their contact card without opening Conversation details.",
    viewports: ["desktop"],
    coveredBy: "group-member-card",
    setup: standardWorld,
    target: (world) => ({ account: ACCOUNT.id, thread: world.group }),
    prepare: async ({ page, world }) => {
      await page.route(/\/threads\/[^/]+\/messages(?:\?.*)?$/, async (route) => {
        const response = await route.fetch();
        if (!response.ok()) return route.fulfill({ response });
        const payload = await response.json();
        const extraMessage = {
          id: "scene-group-guest-msg",
          accountId: ACCOUNT.id,
          threadId: world.group,
          peerId: world.group,
          serverId: "990501",
          senderId: "sim_alex",
          direction: "incoming",
          type: 1,
          body: "Count me in for Saturday!",
          createdAt: "2023-11-14T12:08:00Z",
          version: "scene",
          media: [],
          projection: "official-profile",
        };
        payload.items = [extraMessage, ...(payload.items ?? [])];
        await route.fulfill({ response, json: payload });
      });
      await page.route(/\/v1\/accounts\/[^/]+\/groups\/[^/]+\/members\/sim_alex(?:\?.*)?$/, async (route) => {
        const guest = {
          id: "sim_alex",
          username: "sim_alex",
          displayName: "Alex Rivera",
          roomDisplayName: "Alex (guest)",
          nickname: "Alex Rivera",
          alias: "alex.rivera",
          mentionName: "Alex (guest)",
        };
        await route.fulfill({
          json: {
            groupId: world.group,
            username: "sim_alex",
            state: "present",
            member: guest,
            source: "cached",
          },
        });
      });
    },
    ready: async ({ page, expect }) => {
      await expect(page.getByText("Who is driving on Saturday?")).toBeVisible();
      await expect(page.getByText("Count me in for Saturday!")).toBeVisible();
      await expect(page.getByRole("complementary", { name: "Conversation details" })).toHaveCount(0);
    },
    actions: async ({ page, expect }) => {
      const conversation = page.getByRole("region", { name: "Conversation" });
      // Clicking an uncached non-friend's avatar opens their card and resolves their group member profile.
      await conversation.getByRole("button", { name: "Open contact card for sim_alex", exact: true }).click();
      const card = page.getByRole("dialog", { name: "Contact details" });
      await expect(card).toBeVisible();
      await expect(card.getByRole("heading", { name: "Alex Rivera", exact: true })).toBeVisible();
      await expect(card.getByText("WeChat ID: alex.rivera", { exact: true })).toBeVisible();
      await expect(card.getByRole("button", { name: "Add contact", exact: true })).toBeEnabled();
      await card.getByRole("button", { name: "Close", exact: true }).click();
      await expect(card).toHaveCount(0);

      // Clicking a saved friend's avatar opens their full friend contact card.
      await conversation.getByRole("button", { name: "Open contact card for Mei Chen", exact: true }).first().click();
      await expect(card).toBeVisible();
      await expect(card.getByRole("heading", { name: "Mei Chen", exact: true })).toBeVisible();
      await expect(card.getByRole("textbox", { name: "Remark" })).toBeVisible();
      await expect(card.getByRole("button", { name: "Message", exact: true })).toBeVisible();
    },
  },
  {
    name: "dm-avatar-card",
    route: "chat",
    description: "Clicking the other person's avatar in a direct message opens their contact card without opening Conversation details.",
    viewports: ["desktop"],
    coveredBy: "group-member-card",
    setup: standardWorld,
    target: (world) => ({ account: ACCOUNT.id, thread: world.mei }),
    prepare: async ({ page }) => {
      const syntheticThreads = new Map([
        [
          "gh_scene_library",
          {
            id: "gh_scene_library",
            peerId: "gh_scene_library",
            accountId: ACCOUNT.id,
            displayName: "City Library",
            unreadCount: 0,
            kind: "direct",
            readStateVersion: "0",
            history: null,
            classification: {
              category: "business",
              namespace: "wechat",
              businessKind: "official_account",
              businessType: 0,
              openIm: null,
            },
            lastMessage: {
              id: "gh_scene_library-1",
              type: 1,
              text: "New events this weekend",
              senderId: "gh_scene_library",
              senderName: "City Library",
              direction: "incoming",
              createdAt: "2023-11-14T12:05:00Z",
            },
            sceneServerId: "990601",
          },
        ],
        [
          "biz_scene_photo",
          {
            id: "biz_scene_photo",
            peerId: "biz_scene_photo",
            accountId: ACCOUNT.id,
            displayName: "Street Frames",
            unreadCount: 0,
            kind: "direct",
            readStateVersion: "0",
            history: null,
            classification: {
              category: "business",
              namespace: "wechat",
              businessKind: "photo_account",
              businessType: 1,
              openIm: null,
            },
            lastMessage: {
              id: "biz_scene_photo-1",
              type: 1,
              text: "Autumn gallery is live",
              senderId: "biz_scene_photo",
              senderName: "Street Frames",
              direction: "incoming",
              createdAt: "2023-11-14T12:04:00Z",
            },
            sceneServerId: "990602",
          },
        ],
      ]);
      const threadRow = ({ sceneServerId: _sceneServerId, ...thread }) => thread;
      await page.route(/\/threads(?:\?.*)?$/, async (route) => {
        const response = await route.fetch();
        if (!response.ok()) return route.fulfill({ response });
        const payload = await response.json();
        payload.items = [
          ...(payload.items ?? []),
          ...[...syntheticThreads.values()].map(threadRow),
        ];
        await route.fulfill({ response, json: payload });
      });
      await page.route(/\/threads\/([^/?]+)(?:\?.*)?$/, async (route) => {
        const id = decodeURIComponent(
          new URL(route.request().url()).pathname.split("/").at(-1) ?? "",
        );
        const synthetic = syntheticThreads.get(id);
        if (!synthetic) return route.fallback();
        await route.fulfill({ json: threadRow(synthetic) });
      });
      await page.route(/\/threads\/([^/?]+)\/messages(?:\?.*)?$/, async (route) => {
        const id = decodeURIComponent(
          new URL(route.request().url()).pathname.split("/").at(-2) ?? "",
        );
        const synthetic = syntheticThreads.get(id);
        if (!synthetic) return route.fallback();
        await route.fulfill({
          json: {
            items: [
              {
                id: synthetic.lastMessage.id,
                accountId: ACCOUNT.id,
                threadId: id,
                peerId: id,
                serverId: synthetic.sceneServerId,
                senderId: id,
                direction: "incoming",
                type: 1,
                body: synthetic.lastMessage.text,
                createdAt: synthetic.lastMessage.createdAt,
                version: "scene",
                media: [],
                projection: "official-profile",
              },
            ],
            nextCursor: null,
          },
        });
      });
    },
    ready: async ({ page, expect }) => {
      await expect(page.getByText("Are we still on for lunch tomorrow?")).toBeVisible();
      await expect(page.getByRole("complementary", { name: "Conversation details" })).toHaveCount(0);
    },
    actions: async ({ page, expect }) => {
      const conversation = page.getByRole("region", { name: "Conversation" });
      const card = page.getByRole("dialog", { name: "Contact details" });

      // Clicking an unfollowed Official Account's avatar shows the follow note and hides Add contact.
      await row(page, "City Library").click();
      await expect(conversation.getByText("New events this weekend")).toBeVisible();
      await conversation.getByRole("button", { name: "Open contact card for City Library", exact: true }).click();
      await expect(card).toBeVisible();
      await expect(card.getByRole("heading", { name: "City Library", exact: true })).toBeVisible();
      await expect(card.getByText("Official Account card", { exact: true })).toBeVisible();
      await expect(card.getByText("Follow Official Accounts from WeChat on your phone.", { exact: true })).toBeVisible();
      await expect(card.getByRole("button", { name: "Add contact", exact: true })).toHaveCount(0);
      await card.getByRole("button", { name: "Close", exact: true }).click();
      await expect(card).toHaveCount(0);

      // Clicking an unfollowed Photo Account's avatar resolves its businessKind from thread metadata.
      await row(page, "Street Frames").click();
      await expect(conversation.getByText("Autumn gallery is live")).toBeVisible();
      await conversation.getByRole("button", { name: "Open contact card for Street Frames", exact: true }).click();
      await expect(card).toBeVisible();
      await expect(card.getByRole("heading", { name: "Street Frames", exact: true })).toBeVisible();
      await expect(card.getByText("Photo Account card", { exact: true })).toBeVisible();
      await expect(card.getByText("Follow Official Accounts from WeChat on your phone.", { exact: true })).toHaveCount(0);
      await expect(card.getByRole("button", { name: "Add contact", exact: true })).toHaveCount(0);
      await card.getByRole("button", { name: "Close", exact: true }).click();
      await expect(card).toHaveCount(0);

      // Return to Mei Chen's DM: outgoing avatar stays non-clickable; incoming avatar opens her friend card.
      await row(page, "Mei Chen").click();
      await expect(conversation.getByText("Are we still on for lunch tomorrow?")).toBeVisible();
      await expect(conversation.getByRole("button", { name: "Open contact card for You", exact: true })).toHaveCount(0);
      await conversation.getByRole("button", { name: "Open contact card for Mei Chen", exact: true }).first().click();
      await expect(card).toBeVisible();
      await expect(card.getByRole("heading", { name: "Mei Chen", exact: true })).toBeVisible();
      await expect(card.getByRole("textbox", { name: "Remark" })).toBeVisible();
      await expect(card.getByRole("button", { name: "Message", exact: true })).toBeVisible();
    },
  },
  {
    name: "omni-progressive-search", route: "contacts",
    description: "Contacts opens prefiltered; fast contact results remain usable while message search is pending or fails.",
    viewports: ["desktop", "compact"], setup: standardWorld, target: () => ({ account: ACCOUNT.id }),
    prepare: prepareContactScenes,
    ready: async ({ page, expect }) => { await expect(row(page, "Mei Chen")).toBeVisible(); },
    actions: async ({ page, expect }) => {
      let release;
      const gate = new Promise(resolve => { release = resolve; });
      let messageStarted = false;
      await page.route("**/v1/accounts/*/messages?*", async route => {
        messageStarted = true;
        await gate;
        await route.fulfill({ status: 503, json: { error: { code: "unavailable" } } });
      });
      await page.locator(".search-trigger").click();
      const search = page.getByRole("dialog", { name: "Search everything" });
      await expect(search.getByRole("button", { name: "Friends", exact: true })).toHaveAttribute("aria-pressed", "true");
      await search.getByRole("button", { name: "All", exact: true }).click();
      await search.getByRole("combobox").fill("Mei");
      try {
        await expect.poll(() => messageStarted).toBe(true);
        await expect(search.locator("[cmdk-item]").filter({ hasText: "Mei Chen" })).toBeVisible();
      } finally { release(); }
      await expect(search.getByRole("alert")).toBeVisible();
      await expect(search.locator("[cmdk-item]").filter({ hasText: "Mei Chen" })).toBeVisible();
    },
  },
  ...["friend-requests", "friend-request-review", "omni-search", "omni-message-search", "add-contact"].map(name => ({
    name,
    route: name.startsWith("friend-request") ? "friend-requests" : "contacts",
    description: ({ "friend-requests": "Incoming and sent request history with an actionable Contacts badge.", "friend-request-review": "The shared contact card with request history, privacy choices, acceptance and local-history deletion.", "omni-search": "One search surface for saved contacts, groups, messages and request history.", "omni-message-search": "Message search limits long snippets to two lines while keeping the conversation name, original timestamp and View action visible.", "add-contact": "The shared contact card with a greeting and privacy choices before sending a friend request." })[name],
    viewports: name === "omni-message-search" ? ["desktop", "compact"] : ["desktop", "narrow", "compact"],
    setup: standardWorld,
    prepare: async ({ page }) => {
      await prepareContactScenes({ page });
      if (name === "omni-message-search") await page.route("**/v1/accounts/*/messages?*", async route => {
        const response = await route.fetch();
        const body = await response.json();
        body.items = body.items.map(message => message.body === "I booked the place near the station" ? {
          ...message, body: message.body + ". " + "We can meet there before we walk to the cafe and discuss the weekend plans together. ".repeat(8),
        } : message);
        await route.fulfill({ response, json: body });
      });
    },
    target: () => ({ account: ACCOUNT.id }),
    ready: async ({ page, expect }) => {
      if (name.startsWith("friend-request")) await expect(page.getByText("Casey Morgan", { exact: true })).toBeVisible();
      else await expect(row(page, "Mei Chen")).toBeVisible();
    },
    actions: async ({ page, expect }) => {
      if (name === "friend-request-review") {
        await page.getByRole("button", { name: "Review request", exact: true }).click();
        await expect(page.getByRole("dialog", { name: "Contact details" })).toBeVisible();
      } else if (name === "omni-search" || name === "omni-message-search" || name === "add-contact") {
        await page.locator(".search-trigger").focus();
        const search = page.getByRole("dialog", { name: "Search everything" });
        await expect(search).toBeVisible();
        if (name === "omni-message-search") {
          await search.getByRole("button", { name: "Messages", exact: true }).click();
          await search.getByRole("combobox").fill("station");
          const match = search.locator("[cmdk-item]").filter({ hasText: "I booked the place near the station" });
          await expect(match).toContainText("Mei Chen");
          await expect(match.locator("time")).toBeVisible();
          await expect(match.locator("time")).toHaveAttribute("datetime", /2023-11-14T/);
        }
        if (name === "add-contact") {
          await search.getByRole("button", { name: "Other people", exact: true }).click();
          await search.getByRole("combobox").fill("avery.example");
          await search.locator("[cmdk-item]").filter({ hasText: "Add contact" }).click();
          const add = page.getByRole("dialog", { name: "Contact details" });
          await expect(add).toBeVisible();
          await add.getByRole("textbox", { name: "Friend request message" }).fill("Hello, we met at the book club.");
        }
      }
    },
  })),
  ...[true, false].map(known => ({
    name: known ? "existing-contact-search" : "contact-search-without-reference",
    route: "contacts",
    description: known ? "A server match without a verification ticket opens the saved contact with Message." : "A server match without request material offers View and cannot send a friend request.",
    viewports: ["desktop", "compact"],
    setup: standardWorld,
    target: () => ({ account: ACCOUNT.id }),
    prepare: async ({ page }) => {
      await prepareContactScenes({ page });
      await page.route("**/v1/accounts/*/search/contacts", route => route.fulfill({ json: { displayName: "mei.example", recipientRef: null, expiresAt: 1700001400, source: "wechat", request: null, contactId: known ? "sim_mei" : null } }));
    },
    ready: async ({ page, expect }) => { await expect(row(page, "Mei Chen")).toBeVisible(); },
    actions: async ({ page, expect }) => {
      await page.locator(".search-trigger").focus();
      await page.getByRole("dialog", { name: "Search everything" }).getByRole("button", { name: "Other people", exact: true }).click();
      await page.getByRole("combobox").fill("mei.example");
      const match = page.locator("[cmdk-item]").filter({ hasText: "mei.example" });
      await expect(match).toContainText(known ? "Message" : "View");
      await expect(page.locator("[cmdk-item]").filter({ hasText: "Add contact" })).toHaveCount(0);
      if (!known) {
        await match.click();
        const dialog = page.getByRole("dialog", { name: "Contact details" });
        await expect(dialog).toContainText("This result has no friend-request reference.");
        await expect(dialog.getByRole("button", { name: "Send request", exact: true })).toHaveCount(0);
      }
    },
  })),
  {
    name: "contact-request-retry",
    route: "contacts",
    description: "A lost submission response keeps the original key and greeting until an inspected retry completes.",
    viewports: ["desktop"],
    setup: standardWorld,
    target: () => ({ account: ACCOUNT.id }),
    prepare: async ({ page }) => {
      await prepareContactScenes({ page });
      const attempts = [];
      let sent = false;
      const sentRow = { id: "fr_scene_sent", peerId: "opaque_alias@stranger", displayName: "opaque_alias@stranger", direction: "outgoing", message: "Hello, we met at the book club.", updatedAt: 1700000800, version: "scene-sent-v1", isContact: false, actionable: false, attention: false, state: "request_sent", history: [{ serverId: "0", message: "Hello, we met at the book club.", createdAt: 1700000800, direction: "outgoing" }] };
      await page.route("**/v1/accounts/*/search/contacts", route => route.fulfill({ json: { displayName: "avery.example", recipientRef: "scene-only-reference", expiresAt: 1700001400, source: "wechat", request: sent ? sentRow : null, contactId: null } }));
      await page.route("**/v1/accounts/*/contact-mutations/by-idempotency-key?*", route => route.fulfill({ status: 404, json: { error: { code: "not_found" } } }));
      await page.route("**/v1/accounts/*/contact-requests", async route => {
        if (route.request().method() !== "POST") return route.fulfill({ json: { items: [...requestSceneRows, ...(sent ? [sentRow] : [])], nextCursor: null, pendingIncomingCount: 1, sourceGeneration: "scene", coverage: {}, asOfEventCursor: "0" } });
        if (route.request().postDataJSON().privacy?.hideMyPosts !== true) throw Error("Send omitted the chosen privacy");
        attempts.push({ key: route.request().headers()["idempotency-key"], body: route.request().postData() });
        if (attempts.length === 1) return route.abort("failed");
        if (attempts.length !== 2 || JSON.stringify(attempts[0]) !== JSON.stringify(attempts[1])) throw Error("Request retry changed its original intent");
        sent = true;
        return route.fulfill({ status: 202, json: { id: "scene-send", accountId: ACCOUNT.id, kind: "contact_mutation", state: "succeeded", result: { action: "send_request", remoteOutcome: "accepted", profileProjection: "complete" }, createdAt: FIXED_TIME, updatedAt: FIXED_TIME } });
      });
    },
    ready: async ({ page, expect }) => { await expect(row(page, "Mei Chen")).toBeVisible(); },
    actions: async ({ page, expect }) => {
      await page.locator(".search-trigger").focus();
      await page.getByRole("dialog", { name: "Search everything" }).getByRole("button", { name: "Other people", exact: true }).click();
      await page.getByRole("combobox").fill("avery.example");
      await page.locator("[cmdk-item]").filter({ hasText: "Add contact" }).click();
      const dialog = page.getByRole("dialog", { name: "Contact details" });
      await dialog.getByRole("textbox", { name: "Friend request message" }).fill("Hello, we met at the book club.");
      await dialog.getByRole("switch", { name: "Hide My Posts", exact: true }).check();
      await dialog.getByRole("button", { name: "Send request", exact: true }).click();
      await expect(dialog.getByRole("alert")).toBeVisible();
      await expect(dialog.getByRole("button", { name: "Send request", exact: true })).toHaveCount(0);
      await dialog.getByRole("button", { name: "Check status", exact: true }).click();
      await dialog.getByRole("button", { name: "Retry original request", exact: true }).click();
      await expect(dialog.getByText("Request sent", { exact: true })).toBeVisible();
      await dialog.getByRole("button", { name: "Close", exact: true }).last().click();
      await expect(page.getByRole("combobox")).toHaveValue("avery.example");
      const sentResult = page.locator("[cmdk-item]").filter({ hasText: "Request sent" });
      await expect(sentResult).toContainText("View");
      await expect(page.locator("[cmdk-item]").filter({ hasText: "Add contact" })).toHaveCount(0);
      await sentResult.click();
      await expect(page.getByRole("dialog", { name: "Contact details" })).toBeVisible();
    },
  },
  ...["omni-section-pagination", "omni-pagination-query-change"].map(name => ({
    name, route: "contacts",
    description: "Each search section loads its own cursor, keeps earlier results on retry, deduplicates pages and shows message timestamps; query changes discard late pages.",
    viewports: ["desktop", "compact"], setup: standardWorld, target: () => ({ account: ACCOUNT.id }),
    prepare: prepareContactScenes,
    ready: async ({ page, expect }) => { await expect(row(page, "Mei Chen")).toBeVisible(); },
    actions: async ({ page, expect }) => {
      const reads = [];
      let releaseMessages, releaseStale;
      const messageGate = new Promise(resolve => { releaseMessages = resolve; });
      const staleGate = new Promise(resolve => { releaseStale = resolve; });
      let groupRetries = 0, messagePages = 0, stalePages = 0;
      const person = (id, relation, displayName) => ({ id, username: id, displayName, relation });
      const message = (id, body, createdAt) => ({ id, accountId: ACCOUNT.id, threadId: "sim_mei", body, createdAt, serverId: "123" });
      await page.route(/\/v1\/accounts\/[^/]+\/(contacts|groups|messages)\?.*/, async route => {
        const url = new URL(route.request().url()), query = url.searchParams.get("query"), cursor = url.searchParams.get("cursor");
        if (query !== "needle" && query !== "fresh") return route.continue();
        const resource = url.pathname.split("/").at(-1), relation = url.searchParams.get("relation");
        reads.push({ resource, relation, cursor, query });
        let items = [], nextCursor = null;
        if (query === "fresh") {
          if (resource === "messages") items = [message("fresh", "Fresh query result", null)];
        } else if (resource === "contacts" && relation === "friend") {
          items = [person("friend-one", "friend", "Needle Friend One")];
          if (cursor) { expect(cursor).toBe("friends-next"); items.push(person("friend-two", "friend", "Needle Friend Two")); }
          else nextCursor = "friends-next";
        } else if (resource === "contacts" && relation === "non_contact") {
          items = [person("other-one", "non_contact", "Needle Person One")];
        } else if (resource === "contacts" && relation === "unknown") {
          if (cursor) { expect(cursor).toBe("unknown-next"); items = [person("other-three", "unknown", "Needle Person Three")]; }
          else { items = [person("other-two", "unknown", "Needle Person Two")]; nextCursor = "unknown-next"; }
        } else if (resource === "groups") {
          items = [{ id: "needle-one@chatroom", displayName: "Needle Group One" }];
          if (cursor) {
            expect(cursor).toBe("groups-next");
            if (++groupRetries === 1) return route.fulfill({ status: 503, json: { error: { code: "unavailable" } } });
            items = [{ id: "needle-two@chatroom", displayName: "Needle Group Two" }];
          } else nextCursor = "groups-next";
        } else if (resource === "messages") {
          if (cursor === "messages-next") {
            messagePages++;
            await messageGate;
            items = [message("message-one", "First message match", "2023-11-14T20:03:00Z"), message("message-two", "Second message match", "1700000000"), message("message-no-time", "Message with no timestamp", null)];
            nextCursor = "messages-third";
          } else if (cursor === "messages-third") {
            stalePages++;
            await staleGate;
            items = [message("stale", "Stale page must disappear", null)];
          } else {
            expect(cursor).toBeNull();
            items = [message("message-one", "First message match", "2023-11-14T20:03:00Z")]; nextCursor = "messages-next";
          }
        }
        await route.fulfill({ json: { items, nextCursor } });
      });
      try {
        await page.locator(".search-trigger").click();
        const search = page.getByRole("dialog", { name: "Search everything" });
        await expect(search.getByRole("button", { name: "Friends", exact: true })).toHaveAttribute("aria-pressed", "true");
        await search.getByRole("button", { name: "All", exact: true }).click();
        await search.getByRole("combobox").fill("needle");
        const section = label => search.getByRole("group", { name: label, exact: true });
        const friends = section("Friends"), groups = section("Groups"), messages = section("Messages"), others = section("Other people");
        await expect(friends.locator("[cmdk-item]")).toHaveCount(1);
        await expect(groups.locator("[cmdk-item]")).toHaveCount(1);
        await expect(others.locator("[cmdk-item]")).toHaveCount(2);
        await expect(messages.locator("time")).toHaveAttribute("datetime", "2023-11-14T20:03:00.000Z");
        await expect(messages.locator("time")).toHaveText(/Nov 14, 2023.*8:03 PM/);
        const otherReads = reads.filter(read => read.resource !== "contacts").length;
        await friends.getByRole("button", { name: "Load more Friends", exact: true }).click();
        await expect(friends.locator("[cmdk-item]")).toHaveCount(2);
        await expect(friends.getByRole("button", { name: "Load more Friends", exact: true })).toHaveCount(0);
        expect(reads.filter(read => read.resource !== "contacts").length).toBe(otherReads);
        await others.getByRole("button", { name: "Load more Other people", exact: true }).click();
        await expect(others.locator("[cmdk-item]")).toHaveCount(3);
        await groups.getByRole("button", { name: "Load more Groups", exact: true }).click();
        await expect(groups.getByRole("alert")).toBeVisible();
        await expect(groups.locator("[cmdk-item]")).toHaveCount(1);
        await expect(friends.locator("[cmdk-item]")).toHaveCount(2);
        await groups.getByRole("button", { name: "Load more Groups", exact: true }).click();
        await expect(groups.locator("[cmdk-item]")).toHaveCount(2);
        await expect(groups.getByRole("alert")).toHaveCount(0);
        await messages.getByRole("button", { name: "Load more Messages", exact: true }).click();
        await expect.poll(() => messagePages).toBe(1);
        await expect(messages.getByRole("button", { name: "Load more Messages", exact: true })).toBeDisabled();
        await expect(friends.locator("[cmdk-item]")).toHaveCount(2);
        releaseMessages();
        await expect(messages.locator("[cmdk-item]")).toHaveCount(3);
        await expect(messages.locator("[cmdk-item]").filter({ hasText: "Second message match" }).locator("time")).toHaveAttribute("datetime", "2023-11-14T22:13:20.000Z");
        await expect(messages.locator("[cmdk-item]").filter({ hasText: "Message with no timestamp" }).locator("time")).toHaveCount(0);
        expect(messagePages).toBe(1);
        if (name === "omni-pagination-query-change") {
          await messages.getByRole("button", { name: "Load more Messages", exact: true }).click();
          await expect.poll(() => stalePages).toBe(1);
          await search.getByRole("combobox").fill("fresh");
          await expect(messages).toContainText("Fresh query result");
          releaseStale();
          await expect(search.locator("[cmdk-item]").filter({ hasText: "Stale page must disappear" })).toHaveCount(0);
          await expect(search.locator("[cmdk-item]").filter({ hasText: "First message match" })).toHaveCount(0);
          expect(reads.filter(read => read.query === "fresh").every(read => read.cursor === null)).toBe(true);
        }
      } finally { releaseMessages(); releaseStale(); }
    },
  })),
  ...["contact-search-saved-only", "contact-search-other-people"].map(name => ({
    name, route: "contacts",
    description: "Empty search shows saved contacts; typing adds a separate Other people section with clear source/membership labels and a separate WeChat discovery result.",
    viewports: ["desktop", "compact"], setup: standardWorld, target: () => ({ account: ACCOUNT.id }),
    prepare: async ({ page }) => {
      await prepareContactScenes({ page });
      await page.route(/\/v1\/accounts\/[^/]+\/contacts(?:\?.*)?$/, async route => {
        const response = await route.fetch();
        const body = await response.json();
        const url = new URL(route.request().url());
        const unknown = { id: "sim_mei", username: "sim_mei", displayName: "Mei Chen", relation: "unknown" };
        const nonContact = { id: "sim_outsider", username: "sim_outsider", displayName: "Mei Rivera", relation: "non_contact" };
        const relation = url.searchParams.get("relation");
        const query = url.searchParams.get("query") || "";
        if (relation === "unknown") body.items = query === "Mei" ? [unknown] : [];
        else if (relation === "non_contact") body.items = query === "Mei" ? [nonContact] : [];
        else {
          body.items = body.items.map(row => row.id === "sim_mei" ? unknown : row);
          body.items.push(nonContact);
        }
        await route.fulfill({ response, json: body });
      });
    },
    ready: async ({ page, expect }) => { await expect(row(page, "Daniel Park")).toBeVisible(); },
    actions: async ({ page, expect }) => {
      const reads = [];
      page.on("request", request => {
        const url = new URL(request.url());
        if (/\/contacts$/.test(url.pathname)) reads.push(url);
      });
      await page.locator(".search-trigger").click();
      const search = page.getByRole("dialog", { name: "Search everything" });
      for (const scope of ["Friends", "All"]) {
        await search.getByRole("button", { name: scope, exact: true }).click();
        await expect(search.locator("[cmdk-item]").filter({ hasText: "Daniel Park" })).toContainText("Contact");
        await expect(search.locator("[cmdk-item]").filter({ hasText: "Mei Chen" })).toHaveCount(0);
        await expect(search.locator("[cmdk-item]").filter({ hasText: "Mei Rivera" })).toHaveCount(0);
      }
      expect(reads.length).toBeGreaterThan(0);
      expect(reads.every(url => url.searchParams.get("relation") === "friend")).toBe(true);
      await search.getByRole("combobox").fill("Mei");
      const otherPeople = search.getByRole("group", { name: "Other people", exact: true });
      const unknown = otherPeople.locator("[cmdk-item]").filter({ hasText: "Mei Chen" });
      const nonContact = otherPeople.locator("[cmdk-item]").filter({ hasText: "Mei Rivera" });
      await expect(unknown).toContainText("From local history");
      await expect(nonContact).toContainText("Not friends yet");
      await expect(unknown.getByRole("button", { name: "Message", exact: true })).toHaveCount(0);
      await expect(nonContact.getByRole("button", { name: "Message", exact: true })).toHaveCount(0);
      expect(new Set(reads.map(url => url.searchParams.get("relation")))).toEqual(new Set(["friend", "non_contact", "unknown"]));
      await unknown.getByRole("button", { name: "Details for Mei Chen", exact: true }).click();
      const cachedCard = page.getByRole("dialog", { name: "Contact details" });
      await expect(cachedCard.getByRole("button", { name: "Add contact", exact: true })).toBeVisible();
      await expect(cachedCard.getByRole("button", { name: "Message", exact: true })).toHaveCount(0);
      await expect(cachedCard.getByRole("button", { name: "Share card…", exact: true })).toHaveCount(0);
      await expect(cachedCard.getByRole("radio")).toHaveCount(0);
      await cachedCard.getByRole("button", { name: "Close", exact: true }).click();
      await expect(otherPeople).toBeVisible();
      await search.getByRole("button", { name: "Friends", exact: true }).click();
      await expect(otherPeople).toHaveCount(0);
      await expect(search.getByRole("group", { name: "Add someone on WeChat", exact: true })).toHaveCount(0);
      await search.getByRole("button", { name: "Other people", exact: true }).click();
      await expect(otherPeople).toBeVisible();
      await expect(search.getByRole("group", { name: "Friends", exact: true })).toHaveCount(0);
      if (name === "contact-search-other-people") return;
      await search.getByRole("combobox").fill("avery.example");
      const discovery = search.getByRole("group", { name: "Add someone on WeChat", exact: true });
      await expect(discovery.locator("[cmdk-item]")).toContainText("avery.example");
      await expect(discovery.locator("[cmdk-item]")).toContainText("Add contact");
      await expect(search).not.toContainText("On WeChat");
      await expect(search).not.toContainText("Saved contact");
      await discovery.locator("[cmdk-item]").click();
      const card = page.getByRole("dialog", { name: "Contact details" });
      await expect(card.getByRole("textbox", { name: "Friend request message" })).toBeVisible();
      await expect(card.locator(".contact-detail-identity p")).toHaveCount(0);
    },
  })),
  ...["unknown-contact", "unknown-contact-add", "non-contact"].map(name => ({
    name, route: "info",
    description: "A cached person opens from conversation details; confirmed non-contacts say Not friends yet, unknown membership has no label, and Add contact opens request review without submitting.",
    viewports: ["desktop", "compact"], setup: standardWorld,
    target: () => ({ account: ACCOUNT.id, thread: "sim_mei" }),
    prepare: async ({ page }) => {
      await prepareContactScenes({ page });
      await page.route(/\/v1\/accounts\/[^/]+\/contacts(?:\?.*)?$/, async route => {
        const response = await route.fetch();
        const body = await response.json();
        body.items = body.items.map(row => row.id === "sim_mei" ? { ...row, relation: name === "non-contact" ? "non_contact" : "unknown" } : row);
        await route.fulfill({ response, json: body });
      });
    },
    ready: async ({ page, expect }) => { await expect(page.getByRole("complementary", { name: "Conversation details" })).toBeVisible(); },
    actions: async ({ page, expect }) => {
      let submits = 0, lookups = 0, privacyReads = 0;
      page.on("request", request => {
        const path = new URL(request.url()).pathname;
        if (path.endsWith("/contact-requests") && request.method() === "POST") submits++;
        if (path.endsWith("/search/contacts")) lookups++;
        if (request.method() === "GET" && /\/contacts\/[^/]+$/.test(path)) privacyReads++;
      });
      await page.getByRole("complementary", { name: "Conversation details" }).getByRole("button", { name: "Details", exact: true }).click();
      const card = page.getByRole("dialog", { name: "Contact details" });
      await expect(card.getByText("Contact", { exact: true })).toHaveCount(0);
      await expect(card.getByText("On WeChat", { exact: true })).toHaveCount(0);
      await expect(card.locator(".contact-detail-identity p")).toHaveCount(name === "non-contact" ? 1 : 0);
      if (name === "non-contact") await expect(card.locator(".contact-detail-identity p")).toHaveText("Not friends yet");
      await expect(card.getByRole("radio")).toHaveCount(0);
      await expect(card.getByRole("button", { name: "Remove contact", exact: true })).toHaveCount(0);
      await expect(card.getByRole("button", { name: "Message", exact: true })).toHaveCount(0);
      await expect(card.getByRole("button", { name: "Share card…", exact: true })).toHaveCount(0);
      await expect(card.getByRole("button", { name: "Add contact", exact: true })).toBeVisible();
      if (name === "unknown-contact-add") {
        await card.getByRole("button", { name: "Add contact", exact: true }).click();
        await expect(card.getByRole("textbox", { name: "Friend request message" })).toBeVisible();
        await expect(card.getByRole("radio", { name: "Full access", exact: true })).toBeVisible();
        await expect(card.getByRole("button", { name: "Send request", exact: true })).toBeDisabled();
        expect(lookups).toBe(1);
      }
      expect(submits).toBe(0);
      expect(privacyReads).toBe(0);
    },
  })),
  {
    name: "contact-privacy-cached", route: "contacts",
    description: "Contact details reopen with prefetched canonical privacy and no per-contact lookup.",
    viewports: ["desktop", "compact"], setup: standardWorld, target: () => ({ account: ACCOUNT.id }),
    coveredBy: "contact-details",
    prepare: async ({ page }) => {
      await prepareContactScenes({ page });
      await page.route(/\/v1\/accounts\/[^/]+\/contacts\?/, async route => {
        const response = await route.fetch();
        const payload = await response.json();
        for (const item of payload.items ?? []) {
          if (item.id === "sim_mei") {
            item.privacy = { chatsOnly: false, hideMyPosts: false, hideTheirPosts: true };
            item.privacyVersion = "catalog-version";
          }
        }
        return route.fulfill({ response, json: payload });
      });
    },
    ready: async ({ page, expect }) => { await expect(row(page, "Mei Chen")).toBeVisible(); },
    actions: async ({ page, expect }) => {
      let points = 0;
      await page.route("**/v1/accounts/*/contacts/sim_mei", route => { points++; return route.abort(); });
      const trigger = page.getByRole("button", { name: "Details for Mei Chen", exact: true });
      const dialog = page.getByRole("dialog", { name: "Contact details" });
      for (let i = 0; i < 2; i++) {
        await trigger.focus();
        await trigger.press("Enter");
        await expect(dialog.getByRole("switch", { name: "Hide Their Posts", exact: true })).toBeChecked();
        if (i === 0) await dialog.getByRole("button", { name: "Close", exact: true }).click();
      }
      expect(points).toBe(0);
    },
  },
  ...["contact-details", "contact-details-search", "contact-privacy-unavailable", "contact-privacy-refresh", "contact-privacy-retry", "contact-privacy-syncing"].map(name => ({
    name, route: "contacts",
    description: ({ "contact-details": "A saved contact card reached from the contact list by its keyboard-accessible Details action.", "contact-details-search": "Saved-contact search offers separate Message and Details actions; Details opens the shared card.", "contact-privacy-unavailable": "A contact card omits privacy controls when the hub has no settings.", "contact-privacy-refresh": "Refreshing a contact updates the displayed name and privacy together.", "contact-privacy-retry": "An uncertain privacy save locks edits and retries only the same inspected intent.", "contact-privacy-syncing": "One accepted PATCH waits through pending canonical GETs before showing saved settings, without another mutation." })[name],
    viewports: name === "contact-privacy-retry" ? ["desktop"] : ["desktop", "compact"],
    // The same contact card as these scenes, with only switch states or a focus ring changed.
    coveredBy: { "contact-details-search": "contact-details", "contact-privacy-refresh": "contact-details", "contact-privacy-retry": "contact-privacy-saved", "contact-privacy-syncing": "contact-privacy-saved" }[name],
    setup: standardWorld, target: () => ({ account: ACCOUNT.id }),
    prepare: async ({ page }) => {
      await prepareContactScenes({ page });
      let privacy = { chatsOnly: false, hideMyPosts: false, hideTheirPosts: true };
      const attempts = [];
      let readbackReads = 0;
      let refreshed = false;
      const canRefresh = name === "contact-privacy-refresh";
      await page.route("**/v1/accounts/*/contacts/sim_mei/refresh", route => {
        if (!canRefresh || route.request().method() !== "POST") throw Error("Unexpected contact refresh");
        return route.fulfill({ status: 202, json: { id: "scene-contact-refresh", accountId: ACCOUNT.id, kind: "metadata", state: "running", createdAt: FIXED_TIME, updatedAt: FIXED_TIME } });
      });
      await page.route("**/v1/accounts/*/operations/scene-contact-refresh", route => {
        refreshed = true;
        return route.fulfill({ json: { id: "scene-contact-refresh", accountId: ACCOUNT.id, kind: "metadata", state: "succeeded", result: { recordCount: 1 }, createdAt: FIXED_TIME, updatedAt: FIXED_TIME } });
      });
      await page.route(/\/v1\/accounts\/[^/]+\/contacts\?/, async route => {
        const response = await route.fetch();
        const payload = await response.json();
        for (const item of payload.items ?? []) {
          if (item.id === "sim_mei") {
            delete item.privacy;
            delete item.privacyVersion;
            if (refreshed) {
              item.displayName = "Mei Chen (updated)";
              item.privacy = privacy;
              item.privacyVersion = "scene-privacy-v1";
            }
          }
        }
        return route.fulfill({ response, json: payload });
      });
      await page.route("**/v1/accounts/*/contacts/sim_mei", async route => {
        if (route.request().method() === "GET") {
          const contact = { id: "sim_mei", username: "sim_mei", relation: "friend" };
          if (name === "contact-privacy-unavailable" || (canRefresh && !refreshed)) return route.fulfill({ json: contact });
          if (name === "contact-privacy-syncing" && attempts.length) {
            if (++readbackReads === 1) return route.fulfill({ json: { ...contact, privacyPending: true } });
            await new Promise(resolve => setTimeout(resolve, 600));
          }
          return route.fulfill({ json: { ...contact, privacy, privacyVersion: attempts.length ? "scene-privacy-v2" : "scene-privacy-v1" } });
        }
        if (route.request().method() !== "PATCH") throw Error("Contact changes must use PATCH");
        if (name === "contact-privacy-unavailable") throw Error("Unavailable privacy must not submit a contact change");
        const body = route.request().postDataJSON();
        const expectedHide = name !== "contact-privacy-syncing";
        if (body.expectedVersion !== "scene-privacy-v1" || body.privacy.chatsOnly !== false || body.privacy.hideMyPosts !== expectedHide || body.privacy.hideTheirPosts !== expectedHide) throw Error("Privacy submission lost the selected settings or source version");
        attempts.push({ key: route.request().headers()["idempotency-key"], body: route.request().postData() });
        if (name === "contact-privacy-retry" && attempts.length === 1) return route.abort("failed");
        if (attempts.length > 1 && JSON.stringify(attempts[0]) !== JSON.stringify(attempts[1])) throw Error("Privacy retry changed its original intent");
        privacy = body.privacy;
        return route.fulfill({ status: 202, json: { id: "scene-privacy", accountId: ACCOUNT.id, kind: "contact_mutation", state: "succeeded", result: { action: "update_privacy" }, createdAt: FIXED_TIME, updatedAt: FIXED_TIME } });
      });
      await page.route("**/v1/accounts/*/contact-mutations/by-idempotency-key?*", route => route.fulfill({ status: 404, json: { error: { code: "not_found" } } }));
    },
    ready: async ({ page, expect }) => { await expect(row(page, "Mei Chen")).toBeVisible(); },
    actions: async ({ page, expect }) => {
      if (name === "contact-details-search") {
        await page.locator(".search-trigger").focus();
        const search = page.getByRole("dialog", { name: "Search everything" });
        const match = search.locator("[cmdk-item]").filter({ hasText: "Mei Chen" });
        await expect(match.getByRole("button", { name: "Message", exact: true })).toBeVisible();
        await match.getByRole("button", { name: "Details for Mei Chen", exact: true }).click();
        await expect(search).toHaveCount(0);
      } else {
        const details = page.getByRole("button", { name: "Details for Mei Chen", exact: true });
        await details.focus();
        await expect(details).toBeVisible();
        await details.press("Enter");
      }
      const dialog = page.getByRole("dialog", { name: "Contact details" });
      await expect(dialog).toBeVisible();
      await expect(dialog.getByRole("button", { name: "Message", exact: true })).toBeVisible();
      if (name === "contact-privacy-unavailable") {
        await expect(dialog.locator(".contact-detail-privacy")).toHaveCount(0);
        await expect(dialog.getByRole("alert")).toHaveCount(0);
        await expect(dialog.getByRole("button", { name: "Save privacy", exact: true })).toHaveCount(0);
        return;
      }
      if (name === "contact-privacy-refresh") {
        await dialog.locator(".contact-more summary").click();
        await dialog.getByRole("button", { name: "Refresh contact", exact: true }).click();
        await expect(dialog.getByText("Mei Chen (updated)", { exact: true })).toBeVisible();
        await dialog.locator(".contact-more summary").click();
      }
      const hideMine = dialog.getByRole("switch", { name: "Hide My Posts", exact: true });
      await expect(dialog.getByRole("switch", { name: "Hide Their Posts", exact: true })).toBeChecked();
      await expect(dialog.getByRole("button", { name: "Save privacy", exact: true })).toHaveCount(0);
      if (name === "contact-privacy-retry" || name === "contact-privacy-syncing") {
        let patchCount = 0;
        page.on("request", request => { if (request.method() === "PATCH" && new URL(request.url()).pathname.endsWith("/contacts/sim_mei")) patchCount++; });
        const status = dialog.locator(".contact-privacy-fields .contact-save-status");
        if (name === "contact-privacy-syncing") {
          // Autosaves without a button; the controls stay usable while it saves.
          await dialog.getByRole("switch", { name: "Hide Their Posts", exact: true }).uncheck();
          await expect(status).toHaveText("Saving…");
          await expect(hideMine).toBeEnabled();
          await expect(dialog.getByRole("alert")).toHaveCount(0);
        } else {
          await hideMine.check();
          await expect(status).toContainText("Not confirmed");
          await expect(dialog.locator(".contact-field-problem")).toContainText("The connection dropped while saving.");
          await dialog.getByRole("button", { name: "Close", exact: true }).click();
          const details = page.getByRole("button", { name: "Details for Mei Chen", exact: true });
          await details.focus();
          await details.press("Enter");
          await expect(hideMine).toBeChecked();
          await expect(hideMine).toBeDisabled();
          await status.getByRole("button", { name: "Check", exact: true }).click();
          await status.getByRole("button", { name: "Retry", exact: true }).click();
        }
        await expect(status).toContainText("Saved");
        await expect(dialog.locator(".contact-change-status")).toHaveCount(0);
        await expect(dialog.getByRole("button", { name: "Check status", exact: true })).toHaveCount(0);
        await expect(hideMine).toBeEnabled();
        if (name === "contact-privacy-syncing") {
          await expect(hideMine).not.toBeChecked();
          await expect(dialog.getByRole("switch", { name: "Hide Their Posts", exact: true })).not.toBeChecked();
          await expect(dialog.getByRole("alert")).toHaveCount(0);
          expect(patchCount).toBe(1);
        } else await expect(hideMine).toBeChecked();
        // "Saved" fades, leaving a quiet card.
        await expect(status).toBeEmpty({ timeout: 5_000 });
      }
    },
  })),
  {
    name: "contact-remark-saved", route: "contacts",
    description: "A remark saves through the simulator with the inspected version, shows while WeChat confirms it, then names the contact above their nickname and WeChat ID.",
    viewports: ["desktop", "compact"], setup: standardWorld, target: () => ({ account: ACCOUNT.id }),
    prepare: async ({ page }) => {
      await prepareContactScenes({ page });
      // The simulator has no custom WeChat IDs; give the friend one to show.
      await page.route(/\/v1\/accounts\/[^/]+\/contacts\?/, async route => {
        const response = await route.fetch();
        const payload = await response.json();
        for (const item of payload.items ?? []) if (item.id === "sim_mei") item.alias = "mei.chen";
        return route.fulfill({ response, json: payload });
      });
    },
    ready: async ({ page, expect }) => { await expect(row(page, "Mei Chen")).toBeVisible(); },
    actions: async ({ page, expect }) => {
      const patches = [];
      page.on("request", request => {
        if (request.method() === "PATCH" && new URL(request.url()).pathname.endsWith("/contacts/sim_mei")) patches.push(request.postDataJSON());
      });
      const details = page.getByRole("button", { name: "Details for Mei Chen", exact: true });
      await details.focus();
      await details.press("Enter");
      const dialog = page.getByRole("dialog", { name: "Contact details" });
      const field = dialog.getByRole("textbox", { name: "Remark" });
      await expect(field).toHaveValue("");
      await expect(dialog.getByText("WeChat ID: mei.chen", { exact: true })).toBeVisible();
      const hideTheirs = dialog.getByRole("switch", { name: "Hide Their Posts", exact: true });
      const remarkStatus = dialog.locator(".contact-remark .contact-save-status");
      const privacyStatus = dialog.locator(".contact-privacy-fields .contact-save-status");
      // Two changes in a row, no Save button: privacy saves first, then the remark.
      await field.fill("  Mei (book club) ");
      await hideTheirs.check();
      await expect(dialog.getByRole("button", { name: /^Save/ })).toHaveCount(0);
      await expect(dialog.getByRole("button", { name: "Message", exact: true })).toBeVisible();
      await expect(privacyStatus).toHaveText("Saving…");
      await expect(field).toBeEnabled();
      // Leaving the field saved it at once. The daemon's lookup confirms it right
      // after (the brief "Syncing with WeChat…" state), and the saved remark is trimmed.
      await expect(remarkStatus).toHaveText("Saved", { timeout: 30_000 });
      await expect(field).toHaveValue("Mei (book club)");
      await expect(dialog.getByRole("heading", { name: "Mei (book club)", exact: true })).toBeVisible();
      await expect(dialog.getByText("Nickname: Mei Chen", { exact: true })).toBeVisible();
      await expect(hideTheirs).toBeChecked();
      await expect(dialog.locator(".contact-change-status")).toHaveCount(0);
      await expect(dialog.getByRole("alert")).toHaveCount(0);
      expect(patches).toEqual([
        { privacy: { chatsOnly: false, hideMyPosts: false, hideTheirPosts: true }, expectedVersion: patches[0].expectedVersion },
        { remark: "Mei (book club)", expectedVersion: patches[1].expectedVersion },
      ]);
      await expect(remarkStatus).toBeEmpty({ timeout: 5_000 });
      await expect(privacyStatus).toBeEmpty();
    },
  },
  {
    name: "contact-privacy-saved", route: "contacts",
    description: "Moments selections survive Chats Only and save through the simulator with the original privacy version, without a status banner.",
    viewports: ["desktop", "compact"], setup: standardWorld, target: () => ({ account: ACCOUNT.id }),
    prepare: prepareContactScenes,
    ready: async ({ page, expect }) => { await expect(row(page, "Mei Chen")).toBeVisible(); },
    actions: async ({ page, expect }) => {
      const patches = [];
      page.on("request", request => {
        if (request.method() === "PATCH" && new URL(request.url()).pathname.endsWith("/contacts/sim_mei")) patches.push(request.postDataJSON());
      });
      const details = page.getByRole("button", { name: "Details for Mei Chen", exact: true });
      await details.focus();
      await details.press("Enter");
      const dialog = page.getByRole("dialog", { name: "Contact details" });
      const hideMine = dialog.getByRole("switch", { name: "Hide My Posts", exact: true });
      const status = dialog.locator(".contact-privacy-fields .contact-save-status");
      await expect(hideMine).not.toBeChecked();
      await expect(hideMine).toBeEnabled();
      // Each change saves on its own; it settles once the simulator's contact update arrives.
      const saved = async (count) => {
        await expect.poll(() => patches.length, { timeout: 15_000 }).toBe(count);
        await expect(status).toHaveText("Saved", { timeout: 30_000 });
      };
      await hideMine.check();
      await expect(status).toHaveText("Saving…");
      await saved(1);
      await dialog.getByRole("radio", { name: "Chats Only", exact: true }).check();
      await expect(hideMine).toHaveCount(0);
      await saved(2);
      await dialog.getByRole("radio", { name: "Full access", exact: true }).check();
      await expect(hideMine).toBeChecked();
      await saved(3);
      await expect(status).toBeEmpty({ timeout: 5_000 });
      await expect(dialog.getByRole("button", { name: /^Save/ })).toHaveCount(0);
      await expect(dialog.getByRole("switch", { name: "Hide Their Posts", exact: true })).not.toBeChecked();
      await expect(dialog.locator(".contact-change-status")).toHaveCount(0);
      await expect(dialog.getByRole("alert")).toHaveCount(0);
      expect(patches.map(patch => patch.privacy)).toEqual([
        { chatsOnly: false, hideMyPosts: true, hideTheirPosts: false },
        { chatsOnly: true, hideMyPosts: true, hideTheirPosts: false },
        { chatsOnly: false, hideMyPosts: true, hideTheirPosts: false },
      ]);
    },
  },
  {
    name: "friend-request-privacy-accept", route: "friend-requests",
    description: "Acceptance submits the selected privacy settings together with the exact request version.",
    viewports: ["desktop", "compact"], setup: standardWorld, target: () => ({ account: ACCOUNT.id }),
    prepare: async ({ page }) => {
      await prepareContactScenes({ page });
      let accepted = false;
      const selected = { chatsOnly: true, hideMyPosts: true, hideTheirPosts: false };
      await page.route("**/v1/accounts/*/contact-requests?*", route => route.fulfill({ json: { items: requestSceneRows.map(r => r.id === "fr_scene_casey" && accepted ? { ...r, isContact: true, actionable: false, version: "scene-accepted-v2" } : r), nextCursor: null, pendingIncomingCount: accepted ? 0 : 1 } }));
      await page.route("**/v1/accounts/*/contacts/sim_casey", route => route.fulfill({ json: { privacy: selected, privacyVersion: "scene-privacy-v1" } }));
      await page.route("**/v1/accounts/*/contact-requests/fr_scene_casey/accept", route => {
        const body = route.request().postDataJSON();
        if (body.expectedVersion !== "scene-incoming-v1" || JSON.stringify(body.privacy) !== JSON.stringify({ chatsOnly: true, hideMyPosts: true, hideTheirPosts: false })) throw Error("Acceptance omitted the chosen privacy or current version");
        accepted = true;
        return route.fulfill({ status: 202, json: { id: "scene-accept", accountId: ACCOUNT.id, kind: "contact_mutation", state: "succeeded", result: { action: "accept_request" }, createdAt: FIXED_TIME, updatedAt: FIXED_TIME } });
      });
    },
    ready: async ({ page, expect }) => { await expect(page.getByText("Casey Morgan", { exact: true })).toBeVisible(); },
    actions: async ({ page, expect }) => {
      await page.getByRole("button", { name: "Review request", exact: true }).click();
      const dialog = page.getByRole("dialog", { name: "Contact details" });
      await dialog.getByRole("switch", { name: "Hide My Posts", exact: true }).check();
      await dialog.getByRole("radio", { name: "Chats Only", exact: true }).check();
      await dialog.getByRole("button", { name: "Accept request", exact: true }).click();
      await expect(dialog.locator(".contact-change-status")).toContainText("Request accepted");
      await expect(dialog.getByRole("button", { name: "Accept request", exact: true })).toHaveCount(0);
      await expect(dialog.getByRole("button", { name: "Message", exact: true })).toBeVisible();
      await expect(dialog.getByRole("radio", { name: "Chats Only", exact: true })).toBeChecked();
      await expect(dialog.getByRole("radio", { name: "Full access", exact: true })).toBeEnabled();
    },
  },
  {
    name: "contact-details-sidebar", route: "info",
    description: "A direct-conversation sidebar opens the same contact card and its checked privacy/removal actions.",
    viewports: ["desktop"], setup: standardWorld, target: () => ({ account: ACCOUNT.id, thread: "sim_mei" }),
    prepare: prepareContactScenes,
    ready: async ({ page, expect }) => { await expect(page.getByRole("complementary", { name: "Conversation details" })).toBeVisible(); },
    actions: async ({ page, expect }) => {
      await page.getByRole("complementary", { name: "Conversation details" }).getByRole("button", { name: "Details", exact: true }).click();
      const dialog = page.getByRole("dialog", { name: "Contact details" });
      const hideTheirPosts = dialog.getByRole("switch", { name: "Hide Their Posts", exact: true });
      await expect(hideTheirPosts).toBeVisible();
      await expect(hideTheirPosts).not.toBeChecked();
      await expect(dialog.getByRole("button", { name: "Message", exact: true })).toBeVisible();
      await dialog.locator(".contact-more summary").click();
      await expect(dialog.getByRole("button", { name: "Remove contact", exact: true })).toBeVisible();
    },
  },
  {
    name: "contact-details-remove", route: "contacts",
    description: "Remove contact opens a distinct confirmation that preserves chat history and recovers an uncertain result with the original key.",
    viewports: ["desktop", "compact"], setup: standardWorld, target: () => ({ account: ACCOUNT.id }),
    prepare: async ({ page }) => {
      await prepareContactScenes({ page });
      await page.route("**/v1/accounts/*/contacts/sim_mei", route => route.fulfill({ json: { privacy: { chatsOnly: false, hideMyPosts: false, hideTheirPosts: false }, privacyVersion: "scene-privacy-v1" } }));
      await page.route("**/v1/accounts/*/contact-mutations/by-idempotency-key?*", route => route.fulfill({ status: 404, json: { error: { code: "not_found" } } }));
      const attempts = [];
      await page.route("**/v1/accounts/*/contacts/sim_mei", route => {
        if (route.request().method() !== "DELETE") return route.fallback();
        attempts.push({ key: route.request().headers()["idempotency-key"], body: route.request().postData() });
        if (attempts.length === 1) return route.abort("failed");
        if (attempts.length !== 2 || JSON.stringify(attempts[0]) !== JSON.stringify(attempts[1])) throw Error("Remove contact retry changed the original intent");
        return route.fulfill({ status: 202, json: { id: "scene-remove", accountId: ACCOUNT.id, kind: "contact_mutation", state: "succeeded", result: { action: "remove_contact" }, createdAt: FIXED_TIME, updatedAt: FIXED_TIME } });
      });
    },
    ready: async ({ page, expect }) => { await expect(row(page, "Mei Chen")).toBeVisible(); },
    actions: async ({ page, expect }) => {
      const details = page.getByRole("button", { name: "Details for Mei Chen", exact: true });
      await details.focus(); await details.press("Enter");
      const card = page.getByRole("dialog", { name: "Contact details" });
      await card.locator(".contact-more summary").click();
      await card.getByRole("button", { name: "Remove contact", exact: true }).click();
      const confirmation = page.getByRole("dialog", { name: "Remove contact", exact: true });
      await expect(confirmation).toContainText("Your chat history will be kept.");
      await expect(confirmation.getByRole("button", { name: "Delete local history", exact: true })).toHaveCount(0);
      await confirmation.getByRole("button", { name: "Remove contact", exact: true }).click();
      await expect(confirmation.getByRole("alert")).toBeVisible();
      await expect(confirmation.getByRole("button", { name: "Remove contact", exact: true })).toHaveCount(0);
      await confirmation.getByRole("button", { name: "Check status", exact: true }).click();
      await confirmation.getByRole("button", { name: "Retry original request", exact: true }).click();
      await expect(confirmation.getByRole("status")).toContainText("Contact removed");
    },
  },
  {
    name: "friend-request-delete-history", route: "friend-requests",
    description: "Delete local history removes the request conversation without presenting it as a server decline.",
    viewports: ["desktop"], setup: standardWorld, target: () => ({ account: ACCOUNT.id }),
    prepare: async ({ page }) => {
      await prepareContactScenes({ page });
      await page.route("**/v1/accounts/*/contact-requests/fr_scene_casey", route => {
        if (route.request().method() !== "DELETE" || route.request().postDataJSON().expectedVersion !== "scene-incoming-v1") throw Error("History deletion lost its request version");
        return route.fulfill({ status: 202, json: { id: "scene-delete", accountId: ACCOUNT.id, kind: "contact_mutation", state: "succeeded", result: { action: "delete_request" }, createdAt: FIXED_TIME, updatedAt: FIXED_TIME } });
      });
    },
    ready: async ({ page, expect }) => { await expect(page.getByText("Casey Morgan", { exact: true })).toBeVisible(); },
    actions: async ({ page, expect }) => {
      await page.getByRole("button", { name: "Review request", exact: true }).click();
      const card = page.getByRole("dialog", { name: "Contact details" });
      await card.locator(".contact-more summary").click();
      page.once("dialog", async confirmation => {
        expect(confirmation.message()).toContain("This does not decline the request on WeChat.");
        await confirmation.accept();
      });
      await card.getByRole("button", { name: "Delete local history", exact: true }).click();
      await expect(card.getByRole("status")).toContainText("Local history deleted");
      await expect(card.getByRole("button", { name: "Accept request", exact: true })).toHaveCount(0);
    },
  },
  {
    name: "contacts",
    route: "contacts",
    description: "The contact list of an account.",
    viewports: ["desktop"],
    setup: standardWorld,
    target: () => ({ account: ACCOUNT.id }),
    ready: async ({ page, expect }) => {
      await expect(page.getByRole("heading", { name: "Contacts" })).toBeVisible();
      await expect(row(page, "Mei Chen")).toBeVisible();
    },
  },
  {
    name: "new-chat",
    route: "new-chat",
    description: "The dialog for starting a direct conversation from the contact list.",
    viewports: ["desktop"],
    setup: standardWorld,
    target: () => ({ account: ACCOUNT.id }),
    ready: async ({ page, expect }) => {
      const dialog = page.getByRole("dialog", { name: "New chat" });
      await expect(dialog).toBeVisible();
      await expect(dialog.getByText("Daniel Park")).toBeVisible();
    },
  },
  {
    name: "new-group",
    route: "new-chat",
    description: "The new chat dialog on its New group tab, with two contacts chosen.",
    viewports: ["desktop"],
    setup: standardWorld,
    target: () => ({ account: ACCOUNT.id }),
    actions: async ({ page, expect }) => {
      const dialog = page.getByRole("dialog", { name: "New chat" });
      await dialog.getByRole("tab", { name: "New group" }).click();
      await dialog.getByLabel("Select Mei Chen").check();
      await dialog.getByLabel("Select Daniel Park").check();
      await expect(dialog.getByLabel("Select Daniel Park")).toBeChecked();
    },
    ready: async ({ page, expect }) => {
      await expect(page.getByRole("dialog", { name: "New chat" })).toBeVisible();
    },
  },
  {
    name: "settings",
    route: "settings",
    description: "Settings for the app, the hub and the signed-in account.",
    viewports: ["desktop", "narrow"],
    setup: standardWorld,
    target: () => ({ account: ACCOUNT.id }),
    ready: async ({ page, expect }) => {
      await expect(page.getByRole("heading", { name: "Settings" })).toBeVisible();
      await expect(page.getByText("Automatic downloads")).toBeVisible();
    },
    // The hub address carries the scenes server's port, and the cache totals depend on what was opened.
    mask: (page) => [page.getByText(/^http:\/\/127\.0\.0\.1:\d+$/), page.locator(".cache-usage")],
  },
  {
    name: "hub-picker",
    route: "servers",
    // The app leaves the hub picker's address when it starts with a hub open, so open
    // the hub first and then go to the picker in the app, as a user would.
    start: "accounts",
    description: "The screen for choosing which hub to connect to.",
    viewports: ["desktop", "narrow"],
    setup: async (sim) => {
      await sim.addAccount(ACCOUNT);
      await sim.signIn(ACCOUNT);
      return {};
    },
    target: () => ({}),
    ready: async ({ page, expect }) => {
      await expect(page.getByRole("heading", { name: "Connect to an agent-wechat hub" })).toBeVisible();
    },
    mask: hubAddress,
  },
  {
    name: "desktop-leftover-hub",
    route: "servers",
    description: "The desktop app's first screen when a hub left running by an earlier session holds the local port.",
    viewports: ["desktop", "narrow"],
    setup: async () => ({}),
    prepare: ({ page }) =>
      desktopBridge(page, {
        bootstrapError: LEFTOVER_HUB_SETTINGS.localHubError,
        settings: LEFTOVER_HUB_SETTINGS,
      }),
    target: () => ({}),
    ready: async ({ page, expect }) => {
      await expect(page.getByRole("heading", { name: "Welcome to AgentWechat" })).toBeVisible();
      await expect(page.getByRole("button", { name: "Stop leftover hub" })).toBeVisible();
    },
  },
  {
    name: "desktop-settings",
    route: "servers",
    description: "Desktop settings, including whether this device's hub keeps running while another hub is used.",
    viewports: ["desktop", "narrow"],
    setup: async () => ({}),
    prepare: ({ page }) =>
      desktopBridge(page, {
        bootstrapError: LEFTOVER_HUB_SETTINGS.localHubError,
        settings: LEFTOVER_HUB_SETTINGS,
      }),
    target: () => ({}),
    ready: async ({ page, expect }) => {
      await expect(page.getByRole("heading", { name: "Welcome to AgentWechat" })).toBeVisible();
    },
    actions: async ({ page, expect }) => {
      await page.getByRole("button", { name: "Desktop settings" }).click();
      await expect(page.getByRole("heading", { name: "Desktop settings" })).toBeVisible();
      await expect(page.getByRole("checkbox", { name: "Keep this device’s hub running" })).toBeVisible();
      await expect(page.getByRole("button", { name: "Stop leftover hub" })).toBeVisible();
    },
  },
  {
    name: "desktop-troubleshoot-crashed",
    route: "servers",
    description: "Desktop settings Troubleshoot section after this device's hub exited unexpectedly.",
    viewports: ["desktop", "narrow"],
    setup: async () => ({}),
    prepare: ({ page }) =>
      desktopBridge(page, {
        bootstrapError: CRASHED_HUB_SETTINGS.localHubError,
        settings: CRASHED_HUB_SETTINGS,
      }),
    target: () => ({}),
    ready: async ({ page, expect }) => {
      await expect(page.getByRole("heading", { name: "Welcome to AgentWechat" })).toBeVisible();
    },
    actions: async ({ page, expect }) => {
      await page.getByRole("button", { name: "Desktop settings" }).click();
      await expect(page.getByRole("region", { name: "Troubleshoot" })).toBeVisible();
      await expect(page.getByRole("button", { name: "Restart hub" })).toBeVisible();
      await expect(page.getByRole("link", { name: "Report issue" })).toBeVisible();
    },
  },
  {
    name: "desktop-troubleshoot-official-conflict",
    route: "servers",
    description: "Desktop settings Troubleshoot section when official WeChat is open on this device.",
    viewports: ["desktop", "narrow"],
    setup: async () => ({}),
    prepare: ({ page }) =>
      desktopBridge(page, {
        bootstrapError: OFFICIAL_CONFLICT_HUB_SETTINGS.localHubError,
        settings: OFFICIAL_CONFLICT_HUB_SETTINGS,
      }),
    target: () => ({}),
    ready: async ({ page, expect }) => {
      await expect(page.getByRole("heading", { name: "Welcome to AgentWechat" })).toBeVisible();
    },
    actions: async ({ page, expect }) => {
      await page.getByRole("button", { name: "Desktop settings" }).click();
      await expect(page.getByRole("region", { name: "Troubleshoot" })).toBeVisible();
      await expect(page.getByText("Official WeChat is open on this device").first()).toBeVisible();
      await expect(page.getByRole("button", { name: "Start hub" })).toBeVisible();
    },
  },
  {
    name: "desktop-troubleshoot-stopped",
    route: "servers",
    description: "Desktop settings Troubleshoot section after the user stopped this device's hub.",
    viewports: ["desktop", "narrow"],
    setup: async () => ({}),
    prepare: ({ page }) =>
      desktopBridge(page, {
        bootstrapError: null,
        settings: STOPPED_HUB_SETTINGS,
      }),
    target: () => ({}),
    ready: async ({ page, expect }) => {
      await expect(page.getByRole("heading", { name: "Welcome to AgentWechat" })).toBeVisible();
    },
    actions: async ({ page, expect }) => {
      await page.getByRole("button", { name: "Desktop settings" }).click();
      await expect(page.getByRole("region", { name: "Troubleshoot" })).toBeVisible();
      await expect(page.getByText("This device’s hub is stopped")).toBeVisible();
      await expect(page.getByRole("button", { name: "Start hub" })).toBeVisible();
    },
  },
];

// Synthetic media responses exercise the real picker, dialogs and composer.
// Native protocol/profile acceptance is covered independently in the isolated lab.
async function stickerFixtures(page, cold = false) {
  await page.route(/\/capabilities$/, async route => {const response=await route.fetch();await route.fulfill({response,json:{...await response.json(),stickers:true}});});
  const gif = await readFile(new URL('../../native-client-rust/crates/wechat-simulator/fixtures/sticker.gif', import.meta.url));
  const ids = Array.from({ length: cold ? 48 : 8 }, (_, index) => String(index + 1).padStart(32, '0'));
  const asset = id => ({ id: `sticker-${id}`, accountId: ACCOUNT.id, messageId: null, kind: 'sticker', variant: 'original', actualVariant: 'original', state: 'available', contentType: 'image/gif', byteLength: gif.length, sha256: 'a'.repeat(64), filename: `${id}.gif`, retryable: false, contentUrl: `/v1/accounts/${ACCOUNT.id}/media/sticker-${id}/content`, officialWriteback: 'complete' });
  const pack = (id, name, added) => ({ id, name, description: 'A little encouragement for everyday conversations.', membership: added ? 'added' : 'not_added', contentReadiness: 'available', eligible: true, stickerCount: 8, icon: asset(id), cover: null });
  const packs = [pack('pack.cats', 'Cozy cats', true), pack('pack.vibes', 'Good vibes', true), pack('pack.hello', 'Little hellos', false)];
  const downloaded = new Set();
  const saved = { items: ids.slice(0, cold ? 48 : 6).map(id => ({ id, caption: null, original: cold ? null : asset(id) })), revision: 'b'.repeat(64), freshness: 'profile' };
  const imports = new Map();
  await page.route(/\/jobs\/scene-add(?:-\d+)?$/, route => {
    const job = imports.get(new URL(route.request().url()).pathname.split('/').pop());
    const id = job.stickerId;
    saved.items = [{ id, caption: job.caption, original: asset(id) }, ...saved.items.filter(item => item.id !== id)];
    saved.revision = 'c'.repeat(64);
    return route.fulfill({json:{id:job.id,kind:'sticker_saved',state:'available',result:{profileWriteback:'complete'}}});
  });
  await page.route(/\/custom-stickers(?:\/[^/?]+)?(?:\?.*)?$/, route => {
    const tail = new URL(route.request().url()).pathname.split('/custom-stickers')[1];
    if (route.request().method() === 'POST') {
      const request = route.request();
      const preparationId = request.postDataJSON().source.preparationId;
      if (tail || !/^prep-scene(?:-\d+)?$/.test(preparationId) || !request.headers()['idempotency-key']) return route.fulfill({status:400,json:{error:{code:'invalid_sticker_source'}}});
      if ([...imports.values()].some(job => job.preparationId === preparationId)) throw Error('The UI submitted a successful import twice');
      const sequence = imports.size + 1, id = sequence === 1 ? 'scene-add' : `scene-add-${sequence}`;
      imports.set(id, {id, preparationId, stickerId:String(100 + sequence).padStart(32, '0'), caption:sequence === 1 ? 'Imported sticker' : `Imported sticker ${sequence}`});
      return route.fulfill({status:202,json:{id,kind:'sticker_saved',state:'queued'}});
    }
    if(route.request().method()==='PATCH') {
      const moving=tail.slice(1),after=route.request().postDataJSON().position.afterId;
      const item=saved.items.find(item=>item.id===moving);const rest=saved.items.filter(item=>item.id!==moving);
      rest.splice(after===null ? 0 : rest.findIndex(item=>item.id===after)+1,0,item);saved.items=rest;
      return route.fulfill({status:202,json:{id:'scene-move',kind:'sticker_saved',state:'available',result:{profileWriteback:'complete'}}});
    }
    const item = saved.items.find(item => item.id === tail.slice(1));
    return route.fulfill({ json: tail ? {...item, original: !cold || downloaded.has(item.id) ? asset(item.id) : null} : saved });
  });
  await page.route(/\/sticker-packs(?:\/[^/?]+(?:\/stickers)?)?(?:\?.*)?$/, route => {
    const url = new URL(route.request().url()), rest = url.pathname.split('/sticker-packs')[1];
    if (rest.endsWith('/stickers')) { const packId = rest.split('/')[1]; return route.fulfill({ json: { packId, items: ids.map((id, index) => ({ id, packId, ordinal: index + 1, caption: ['Hello!', 'Thank you', 'You got this', 'Nice work', 'Yes!', 'Good night', 'Please', 'Cheers'][index], captions: [], original: cold ? null : asset(id), thumbnail: cold ? {...asset(id),id:`sticker_preview_${id}`,state:downloaded.has(`sticker_preview_${id}`) ? "available" : "pending"} : null })) } }); }
    if (rest) return route.fulfill({ json: packs.find(pack => pack.id === rest.slice(1)) });
    return route.fulfill({ json: { items: url.searchParams.get('membership') === 'added' ? packs.filter(pack => pack.membership === 'added') : packs, nextCursor: null, coverage: url.searchParams.has('membership') ? 'account_added' : 'available_feed' } });
  });
  await page.route(/\/sticker-downloads$/, route => {
    const input=route.request().postDataJSON();downloaded.add(input.assetId || input.stickerId);
    return route.fulfill({status:202,json:{id:'scene-download',state:'available'}});
  });
  await page.route(/\/media\/sticker_preview_[^/]+$/, route => route.fulfill({json:{...asset('preview'),id:new URL(route.request().url()).pathname.split('/').pop()}}));
  await page.route(/\/media\/sticker(?:-|_preview_)[^/]+\/content(?:\?.*)?$/, route => route.fulfill({ body: gif, contentType: 'image/gif' }));
}

// Files the import scenes drop, and what the mocked hub knows about each. Files with
// a `file` are real fixtures the UI measures itself; the PNGs are drawn in the page.
const stickerGif = '../../native-client-rust/crates/wechat-simulator/fixtures/sticker.gif';
const importSources = {
  'afternoon-walk.mp4': { kind: 'video', type: 'video/mp4', width: 1280, height: 858, durationMs: 4000, file: '../../../docs/demo/gallery/fixtures/media/afternoon-walk.mp4' },
  'photo.png': { kind: 'image', type: 'image/png', width: 800, height: 600 },
  'poster.png': { kind: 'image', type: 'image/png', width: 1600, height: 1200 },
  'wave-1.gif': { kind: 'gif', type: 'image/gif', width: 96, height: 96, durationMs: 1000, file: stickerGif },
  'wave-2.gif': { kind: 'gif', type: 'image/gif', width: 96, height: 96, durationMs: 1000, file: stickerGif },
};

/**
 * Uploads and preparations that follow the hub's rules closely enough to show real
 * sizes: images keep their size unless shrunk, video defaults to 240 px and 10 fps, and
 * results over 1 MiB, 200 frames or 10 s fail with the hub's codes. Returns the requests.
 */
async function stickerPreparations(page) {
  const gif = await readFile(new URL(stickerGif, import.meta.url));
  const requests = [];
  await page.route(/\/uploads$/, route => {
    const name = /filename="([^"]+)"/.exec(route.request().postDataBuffer()?.toString('latin1') ?? '')?.[1] ?? 'unknown';
    return route.fulfill({ json: { id: `source-${name}`, name, mediaType: importSources[name]?.type ?? 'application/octet-stream', byteLength: 1, sha256: 'd'.repeat(64), createdAt: '2026-01-01T00:00:00Z' } });
  });
  await page.route(/\/sticker-preparations$/, route => {
    const input = route.request().postDataJSON();
    requests.push(input);
    const id = requests.length === 1 ? 'prep-scene' : `prep-scene-${requests.length}`;
    const fail = reason => route.fulfill({ json: { id, kind: 'sticker_prepare', state: 'failed', phase: 'preparing', reason, retryable: false } });
    const source = importSources[input.sourceId.replace(/^source-/, '')];
    const video = source.kind === 'video', longest = Math.max(source.width, source.height);
    if (!video && input.fps !== null) return fail('sticker_option_unsupported');
    if (!video && input.maxEdge === null && longest > 1024) return fail('sticker_adjustment_required');
    const scale = Math.min(1, (input.maxEdge ?? (video ? 240 : longest)) / longest);
    const width = Math.round(source.width * scale), height = Math.round(source.height * scale);
    const durationMs = input.trim?.durationMs ?? source.durationMs ?? 0;
    const frames = video ? Math.ceil((input.fps ?? 10) * durationMs / 1000) : source.kind === 'gif' ? 2 : 1;
    if (frames > 200 || durationMs > 10_000) return fail('sticker_adjustment_required');
    const byteLength = source.kind === 'gif' && scale === 1 && !input.trim ? gif.length : Math.round(width * height * frames * (video ? 0.12 : 0.6));
    if (byteLength > 1024 * 1024) return fail('sticker_output_size_limit');
    const asset = { id: `sticker-prepared-${id}`, state: 'available', contentType: 'image/gif', sha256: 'a'.repeat(64), byteLength };
    return route.fulfill({ json: { id, kind: 'sticker_prepare', state: 'available', result: { id, sourceId: input.sourceId, original: asset, preview: asset, contactSheet: asset, width, height, durationMs, transformations: [], warnings: [], expiresAt: 9999999999 } } });
  });
  return requests;
}

async function dropStickerFiles(page, names) {
  const files = await Promise.all(names.map(async name => {
    const source = importSources[name];
    return { name, type: source.type, width: source.width, height: source.height, encoded: source.file ? (await readFile(new URL(source.file, import.meta.url))).toString('base64') : null };
  }));
  await page.locator('.sticker-tray').evaluate(async (tray, files) => {
    const transfer = new DataTransfer();
    for (const file of files) {
      let blob;
      if (file.encoded) blob = new Blob([Uint8Array.from(atob(file.encoded), c => c.charCodeAt(0))]);
      else {
        const canvas = new OffscreenCanvas(file.width, file.height), context = canvas.getContext('2d');
        context.fillStyle = '#9fd3b8'; context.fillRect(0, 0, file.width, file.height);
        blob = await canvas.convertToBlob({ type: 'image/png' });
      }
      transfer.items.add(new File([blob], file.name, { type: file.type }));
    }
    tray.dispatchEvent(new DragEvent('drop', { bubbles: true, cancelable: true, dataTransfer: transfer }));
  }, files);
}

for (const mode of ['picker', 'edit', 'dragging', 'packs', 'pack-detail', 'import', 'import-adjust', 'import-saved', 'import-retry', 'lazy-loading', 'loading']) {
  scenes.push({
    name: `stickers-${mode}`,
    route: 'chat',
    description: { loading: 'Added pack contents show loading until the response arrives, with empty state only after an empty response.', 'lazy-loading': 'Missing Saved originals and pack thumbnails load on visibility, including after scrolling.', picker: 'Composer-anchored Saved picker with labeled added-pack tabs.', edit: 'Saved edit mode stays inside the composer tray with removal, visible drag feedback, Escape cancellation and keyboard placement.', dragging: 'Holding a Saved sticker shows its existing image under the pointer, dims the source and marks its drop position without staging a send.', packs: 'Official pack browser shows added and available packs in one dialog.', 'pack-detail': 'Official pack detail has complete contents, captions, membership and a copyable ID.', import: 'Add to Saved shows each prepared file with its size, bytes and length, a size slider with a phone-size mark, a note when an image is shrunk to 1024 px, and smoothness, start and length for video, with one primary Add action.', 'import-adjust': 'Moving a slider prepares again after a pause, returns to an earlier setting without preparing it again, keeps Add off until the row matches its controls, and explains a result too large to send.','import-saved': 'A completed asynchronous import closes the dialog and selects Saved without reopening the picker or resubmitting the item.', 'import-retry': 'A partial import keeps its per-file results open; retry submits only the remaining item before returning to Saved.' }[mode],
    viewports: ['desktop', 'narrow', 'compact'],
    // These imports end on the Saved picker with one more sticker in it.
    coveredBy: { 'import-saved': 'stickers-picker', 'import-retry': 'stickers-picker' }[mode],
    preservePointer: mode === 'dragging',
    setup: standardWorld,
    target: world => ({ account: ACCOUNT.id, thread: world.mei }),
    prepare: async ({ page }) => stickerFixtures(page, mode === "lazy-loading"),
    ready: async ({ page, expect }) => { await expect(page.getByText('I booked the place near the station')).toBeVisible(); },
    actions: async ({ page, expect }) => {
      await page.getByRole('button', { name: 'Stickers', exact: true }).click();
      await expect(page.getByRole('region', { name: 'Sticker picker' })).toBeVisible();
      await expect(page.getByRole('tab', { name: 'Cozy cats' })).toBeVisible();
      if (mode === 'loading') {
        let finish;
        const response = new Promise(resolve => { finish = resolve; });
        await page.route(/\/sticker-packs\/pack.cats\/stickers(?:\?.*)?$/, async route => {
          await response;
          await route.fulfill({ json: { packId: 'pack.cats', items: [] } });
        });
        await page.getByRole('tab', { name: 'Cozy cats' }).click();
        await expect(page.getByRole('region', { name: 'Sticker picker' }).getByRole('status')).toHaveText('Loading stickers…');
        await expect(page.getByText('No stickers here yet')).toHaveCount(0);
        finish();
        await expect(page.getByRole('region', { name: 'Sticker picker' }).getByRole('status')).toHaveText('No stickers here yet');
        await page.getByRole('tab', { name: 'Cozy cats' }).click();
        await expect(page.getByRole('region', { name: 'Sticker picker' }).getByRole('status')).toHaveText('No stickers here yet');
        let finishNext;
        const nextResponse = new Promise(resolve => { finishNext = resolve; });
        await page.route(/\/sticker-packs\/pack.vibes\/stickers(?:\?.*)?$/, async route => {
          await nextResponse;
          await route.fulfill({ json: { packId: 'pack.vibes', items: [] } });
        });
        await page.getByRole('tab', { name: 'Good vibes' }).click();
        await expect(page.getByRole('region', { name: 'Sticker picker' }).getByRole('status')).toHaveText('Loading stickers…');
        await expect(page.getByText('No stickers here yet')).toHaveCount(0);
        finishNext();
        await expect(page.getByRole('region', { name: 'Sticker picker' }).getByRole('status')).toHaveText('No stickers here yet');
      }
      if (mode === 'lazy-loading') {
        await expect(page.locator('.sticker-cell img').first()).toBeVisible();
        await expect.poll(()=>page.locator('.sticker-cell img').count()).toBeGreaterThan(3);
        expect(await page.locator('.sticker-cell img').count()).toBeLessThan(25);
        await page.locator('.sticker-cell').nth(24).scrollIntoViewIfNeeded();
        await expect(page.locator('.sticker-cell').nth(24).locator('img')).toBeVisible();
        // Verify React preview-error wiring on Good vibes: failing thumbnails fire
        // StickerImage's onPreviewError, rerun StickerTileImage's effect, and share one pack download.
        let vibesArchiveReady = false;
        const vibesPreviewAttempts = [], vibesFallbackDownloads = [];
        const vibesGif = await readFile(new URL(stickerGif, import.meta.url));
        const vibesAsset = id => ({ id: `sticker-vibes-${id}`, accountId: ACCOUNT.id, messageId: null, kind: 'sticker', variant: 'original', actualVariant: 'original', state: 'available', contentType: 'image/gif', byteLength: vibesGif.length, sha256: 'a'.repeat(64), filename: `${id}.gif`, retryable: false, contentUrl: `/v1/accounts/${ACCOUNT.id}/media/sticker-vibes-${id}/content`, officialWriteback: 'complete' });
        const vibesIds = Array.from({ length: 12 }, (_, index) => String(index + 1).padStart(32, '0'));
        const vibesItem = (id, index) => ({ id, packId: 'pack.vibes', ordinal: index + 1, caption: null, captions: [], original: vibesArchiveReady ? vibesAsset(id) : null, thumbnail: { ...vibesAsset(id), id: `sticker_preview_vibes_${id}`, state: 'pending' } });
        const vibesListRoute = route => route.fulfill({ json: { packId: 'pack.vibes', items: vibesIds.map(vibesItem) } });
        const vibesItemRoute = route => {
          const id = new URL(route.request().url()).pathname.split('/').pop();
          return route.fulfill({ json: vibesItem(id, Math.max(0, vibesIds.indexOf(id))) });
        };
        const vibesDownloadRoute = route => {
          const input = route.request().postDataJSON();
          if (input.assetId?.startsWith('sticker_preview_vibes_')) {
            vibesPreviewAttempts.push(input.assetId);
            const odd = Number(input.assetId.slice(-1)) % 2 === 1;
            return route.fulfill({ status: 202, json: odd ? { id: 'scene-preview-fail', state: 'failed', reason: 'media_not_cached' } : { id: 'scene-preview-pending', state: 'available' } });
          }
          if (input.packId === 'pack.vibes') {
            vibesFallbackDownloads.push(input);
            vibesArchiveReady = true;
            return route.fulfill({ status: 202, json: { id: 'scene-pack-fallback', state: 'available' } });
          }
          return route.fallback();
        };
        const vibesMediaRoute = route => route.fulfill({ json: { ...vibesAsset('preview'), id: new URL(route.request().url()).pathname.split('/').pop(), state: 'pending' } });
        await page.route(/\/sticker-packs\/pack\.vibes\/stickers(?:\?.*)?$/, vibesListRoute);
        await page.route(/\/sticker-packs\/pack\.vibes\/stickers\/[^/?]+(?:\?.*)?$/, vibesItemRoute);
        await page.route(/\/sticker-downloads$/, vibesDownloadRoute);
        await page.route(/\/media\/sticker_preview_vibes_[^/]+$/, vibesMediaRoute);
        await page.getByRole('tab', { name: 'Good vibes' }).click();
        await expect(page.locator('.sticker-cell img').first()).toBeVisible();
        await expect.poll(() => page.locator('.sticker-cell img').count()).toBeGreaterThan(3);
        expect(vibesPreviewAttempts.length).toBeGreaterThan(3);
        expect(vibesFallbackDownloads).toEqual([{ packId: 'pack.vibes' }]);
        // Switch tabs before unrouting so remaining Good vibes tiles unmount cleanly
        // and reset .sticker-tabs scrollLeft so narrow/compact captures stay unchanged.
        await page.getByRole('tab',{name:'Cozy cats'}).click();
        await page.locator('.sticker-tabs').evaluate(el => { el.scrollLeft = 0; });
        await page.unroute(/\/sticker-packs\/pack\.vibes\/stickers(?:\?.*)?$/, vibesListRoute);
        await page.unroute(/\/sticker-packs\/pack\.vibes\/stickers\/[^/?]+(?:\?.*)?$/, vibesItemRoute);
        await page.unroute(/\/sticker-downloads$/, vibesDownloadRoute);
        await page.unroute(/\/media\/sticker_preview_vibes_[^/]+$/, vibesMediaRoute);
        await page.locator('.sticker-grid').evaluate(el=>el.scrollTop=0);
        await expect(page.locator('.sticker-cell img').first()).toBeVisible();
        expect(await page.locator('.sticker-cell img').count()).toBeLessThan(48);
        await page.locator('.sticker-cell').last().scrollIntoViewIfNeeded();
        await expect(page.locator('.sticker-cell').last().locator('img')).toBeVisible();
        await expect(page.locator('.sticker-draft')).toHaveCount(0);
        await page.locator('.sticker-grid').evaluate(el=>el.scrollTop=0);
      }
      if (mode === 'edit' || mode === 'dragging') {
        await expect(page.getByRole('button', { name: 'Edit', exact: true })).toBeEnabled();
        if (mode === 'edit') await page.getByRole('button', { name: 'Edit', exact: true }).click();
        const first=page.locator('.sticker-cell').first(),last=page.locator('.sticker-cell').last();
        await expect(first.locator('img')).toBeVisible();
        const moving=await first.getAttribute('data-sticker-id'),src=await first.locator('img').getAttribute('src');
        const from=await first.boundingBox();
        await page.mouse.move(from.x+from.width/2,from.y+from.height/3);await page.mouse.down();
        await expect(page.getByText('Drag to reorder')).toBeVisible();
        const to=await last.boundingBox(),ghost=page.locator('.sticker-drag-preview');
        await page.mouse.move(to.x+to.width-4,to.y+to.height/3,{steps:8});
        await expect(ghost).toBeVisible();
        await expect(ghost).toHaveAttribute('data-sticker-drag-id',moving);
        await expect(ghost.locator('img')).toHaveAttribute('src',src);
        await expect(first).toHaveClass(/is-drag-source/);
        await expect(last).toHaveAttribute('data-drop-side','after');
        const previewBox = await ghost.boundingBox();
        expect(previewBox.x).toBeLessThan(to.x+to.width-4);
        expect(previewBox.x+previewBox.width).toBeGreaterThan(to.x+to.width-4);
        await expect(page.locator('.sticker-draft')).toHaveCount(0);
        if (mode === 'edit') {
          await page.keyboard.press('Escape'); await expect(ghost).toHaveCount(0); await page.mouse.up();
          await expect(page.locator('.sticker-cell').first()).toHaveAttribute('data-sticker-id',moving);
          await expect(page.getByRole('region',{name:'Sticker picker'})).toBeVisible();
          await page.mouse.move(from.x+from.width/2,from.y+from.height/3);await page.mouse.down();
          await page.mouse.move(to.x+to.width-4,to.y+to.height/3,{steps:8});await page.mouse.up();
          await expect(ghost).toHaveCount(0);
          await expect(page.locator('.sticker-cell').last()).toHaveAttribute('data-sticker-id',moving);
          await expect(page.locator('.sticker-draft')).toHaveCount(0);
          await page.getByRole('button',{name:'Done',exact:true}).focus();await page.keyboard.press('Enter');
          await page.locator('.sticker-tile').first().focus();await page.keyboard.press('Enter');
          await expect(page.locator('.sticker-draft')).toHaveCount(1);
          await page.locator('.sticker-draft button').click();
          await page.getByRole('button',{name:'Stickers',exact:true}).click();
          await expect(page.getByRole('button',{name:'Edit',exact:true})).toBeEnabled();
          await page.getByRole('button',{name:'Edit',exact:true}).click();
        }
      }
      if (mode === 'packs' || mode === 'pack-detail') {
        await page.getByRole('button', { name: 'Browse packs', exact: true }).click();
        await expect(page.getByRole('dialog', { name: 'Browse packs' })).toBeVisible();
        if (mode === 'pack-detail') {
          let detailReads=0;
          page.on('request',request=>{if(new URL(request.url()).pathname.includes('/sticker-packs/pack.hello'))detailReads++;});
          await page.getByRole('button', { name: /Little hellos Preview pack/ }).click();
          await expect(page.getByRole('dialog', { name: 'Little hellos' })).toBeVisible();
          const initialReads=detailReads;expect(initialReads).toBe(2);
          await page.getByRole('button',{name:'Back',exact:true}).click();
          await page.getByRole('button', { name: /Little hellos Preview pack/ }).click();
          await expect(page.getByRole('dialog', { name: 'Little hellos' })).toBeVisible();
          expect(detailReads).toBe(initialReads);
          await page.locator('.sticker-pack-item').first().click(); await expect(page.locator('.sticker-draft')).toHaveCount(0); await expect(page.locator('.sticker-detail-cover img')).toBeVisible(); }
      }
      if (mode.startsWith('import')) {
        if (mode === 'import-saved') await page.getByRole('tab', { name: 'Cozy cats' }).click();
        const prepared = await stickerPreparations(page);
        const files = { import: ['afternoon-walk.mp4', 'photo.png', 'poster.png', 'wave-1.gif'], 'import-adjust': ['afternoon-walk.mp4'], 'import-retry': ['wave-1.gif', 'wave-2.gif'] }[mode] ?? ['wave-1.gif'];
        await dropStickerFiles(page, files);
        await expect(page.locator('.composer-attachments')).toHaveCount(0);
        const dialog = page.getByRole('dialog', { name: 'Add to Saved' });
        await expect(dialog.getByRole('button', { name: 'Done', exact: true })).toHaveCount(0);
        await expect(dialog.getByRole('button', { name: `Add ${files.length}`, exact: true })).toBeEnabled();
        const options = name => dialog.getByRole('group', { name: `Options for ${name}` });
        const requestFor = name => prepared.find(request => request.sourceId === `source-${name}`);
        if (mode === 'import') {
          const video = options('afternoon-walk.mp4');
          await expect(video.getByRole('slider', { name: 'Size' })).toHaveAttribute('aria-valuetext', '240 pixels');
          await expect(video.getByRole('slider', { name: 'Smoothness' })).toHaveAttribute('aria-valuetext', '10 frames per second');
          await expect(video.getByRole('slider', { name: 'Start' })).toHaveAttribute('aria-valuetext', '0.0 seconds');
          await expect(video.getByRole('slider', { name: 'Length' })).toHaveAttribute('aria-valuetext', '4.0 seconds');
          await expect(options('photo.png').getByRole('slider', { name: 'Size' })).toHaveAttribute('aria-valuetext', 'Original size, 800 pixels');
          await expect(options('poster.png').getByRole('slider', { name: 'Size' })).toHaveAttribute('aria-valuetext', '1024 pixels');
          await expect(options('poster.png').getByText("Shrunk to WeChat's 1024 px limit.")).toBeVisible();
          await expect(options('wave-1.gif').getByRole('slider')).toHaveCount(0);
          for (const text of ['240 × 161 · 181 KB · 4.0s', '800 × 600 · 281 KB', '1024 × 768 · 461 KB', '96 × 96 · 5 KB · 1.0s']) await expect(dialog.getByText(text, { exact: true })).toBeVisible();
          expect(prepared).toHaveLength(4);
          expect(requestFor('afternoon-walk.mp4')).toMatchObject({ fit: false, maxEdge: 240, fps: 10, trim: null });
          expect(requestFor('photo.png')).toMatchObject({ fit: false, maxEdge: null, fps: null, trim: null });
          expect(requestFor('poster.png')).toMatchObject({ fit: false, maxEdge: 1024, fps: null, trim: null });
          expect(requestFor('wave-1.gif')).toMatchObject({ fit: false, maxEdge: null, fps: null, trim: null });
          await dialog.locator('.sticker-import-list').evaluate(list => { list.scrollTop = 0; });
        }
        if (mode === 'import-adjust') {
          const size = dialog.getByRole('slider', { name: 'Size' }), add = dialog.locator('.sticker-add-submit');
          await expect(dialog.getByText('240 × 161 · 181 KB · 4.0s', { exact: true })).toBeVisible();
          await size.focus();
          for (let step = 0; step < 4; step++) await page.keyboard.press('ArrowRight');
          await expect(size).toHaveAttribute('aria-valuetext', '640 pixels');
          await expect(add).toBeDisabled();
          await expect(dialog.getByRole('alert')).toHaveText(/^Too large to send/);
          // Only the size the slider rested on was prepared, not the stops passed on the way.
          expect(prepared).toHaveLength(2);
          expect(prepared[1]).toMatchObject({ maxEdge: 640, fps: 10, trim: null });
          for (let step = 0; step < 4; step++) await page.keyboard.press('ArrowLeft');
          await expect(add).toHaveText('Add 1');
          await expect(add).toBeEnabled();
          await expect(dialog.getByRole('alert')).toHaveCount(0);
          await dialog.getByRole('slider', { name: 'Smoothness' }).focus();
          await page.keyboard.press('ArrowRight');
          await expect(dialog.getByText('240 × 161 · 217 KB · 4.0s', { exact: true })).toBeVisible();
          await dialog.getByRole('slider', { name: 'Length' }).focus();
          for (let step = 0; step < 10; step++) await page.keyboard.press('ArrowLeft');
          await expect(dialog.getByText('240 × 161 · 163 KB · 3.0s', { exact: true })).toBeVisible();
          // Returning to 240 px reused its result, so only the two new settings were prepared.
          expect(prepared).toHaveLength(4);
          expect(prepared[2]).toMatchObject({ maxEdge: 240, fps: 12, trim: null });
          expect(prepared[3]).toMatchObject({ maxEdge: 240, fps: 12, trim: { startMs: 0, durationMs: 3000 } });
          await size.focus();
          await page.keyboard.press('End');
          await expect(size).toHaveAttribute('aria-valuetext', '1024 pixels');
          await expect(dialog.getByRole('alert')).toHaveText(/^Too large to send/);
          await expect(add).toBeDisabled();
          await size.blur();
        }
        if (mode === 'import-saved') {
          let finish;
          await page.route(/\/jobs\/scene-add$/, async route => { await new Promise(resolve => { finish = resolve; }); await route.fallback(); });
          await page.getByRole('button', { name: 'Add 1', exact: true }).click();
          await expect(dialog.getByRole('button', { name: 'Saving…', exact: true })).toBeDisabled();
          await dialog.press('Escape'); await expect(dialog).toBeVisible();
          await expect.poll(() => typeof finish).toBe('function'); finish();
          await expect(dialog).toHaveCount(0);
          await expect(page.getByRole('tab', { name: 'Saved', exact: true })).toHaveAttribute('aria-selected', 'true');
          await expect(page.locator('.sticker-cell')).toHaveCount(7);
          await expect(page.getByRole('button', { name: 'Imported sticker', exact: true })).toBeVisible();
          await expect(page.locator('.sticker-draft')).toHaveCount(0);
          await expect(page.getByRole('alert')).toHaveCount(0);
        }
        if (mode === 'import-retry') {
          let attempts = 0, retryKey;
          await page.route(/\/custom-stickers$/, async route => {
            const request = route.request();
            if (request.method() === 'POST' && request.postDataJSON().source.preparationId === 'prep-scene-2') {
              attempts++;
              if (attempts === 1) { retryKey = request.headers()['idempotency-key']; return route.fulfill({status:503,json:{error:{code:'service_unavailable'}}}); }
              expect(request.headers()['idempotency-key']).toBe(retryKey);
            }
            await route.fallback();
          });
          await dialog.getByRole('button', { name: 'Add 2', exact: true }).click();
          await expect(dialog.getByText('Added', { exact: true })).toHaveCount(1);
          await expect(dialog.getByRole('alert')).toHaveCount(1);
          await expect(dialog.getByRole('button', { name: 'Add 1', exact: true })).toBeEnabled();
          await dialog.getByRole('button', { name: 'Add 1', exact: true }).click();
          await expect(dialog).toHaveCount(0);
          await expect(page.locator('.sticker-cell')).toHaveCount(8);
          expect(attempts).toBe(2);
          await expect(page.locator('.sticker-draft')).toHaveCount(0);
        }
      }
    },
  });
}

// Synthetic Calls Protocol v3 scenes using page.route + page.routeWebSocket so
// every scene exercises NativeCallsClient, CallController and the real UI offline.
const CALL_SCENE_CAPABILITIES = {
  directAudio: true,
  directVideo: true,
  conferenceCreate: true,
  conferenceJoin: true,
  conferenceInvite: true,
  conferenceVideo: true,
};
const CALL_SCENE_AUDIO_FORMAT = { sampleRate: 16000, channels: 1, frameMs: 20 };

export function encodeWxcmJpeg(trackId, generation, jpegBytes, rotationFlag = 0) {
  const buf = Buffer.alloc(36 + jpegBytes.length);
  buf.write("WXCM", 0, "ascii");
  buf[4] = 3; // protocol version
  buf[5] = 4; // WXCM_PAYLOAD_JPEG
  buf.writeUInt16BE(0x0001 | rotationFlag, 6); // keyframe + rotation
  buf.writeUInt32BE(trackId, 8);
  buf.writeUInt32BE(generation, 12);
  buf.writeBigUInt64BE(1n, 16);
  buf.writeBigUInt64BE(1_000_000n, 24);
  buf.writeUInt32BE(jpegBytes.length, 32);
  Buffer.from(jpegBytes).copy(buf, 36);
  return buf;
}

export async function prepareCallScene(page, options = {}) {
  let controlWs = null;
  const {
    availability = { busy: false, ownedByThisClient: false },
    currentOffer = null,
    currentCall = null,
    conferenceInvitations = [],
    videoTracks = [],
    onDial = null,
    onAnswer = null,
    onConferenceStart = null,
    mediaFrames = [],
  } = options;
  const ticket = "b".repeat(64);

  // Provide deterministic headless mediaDevices so camera preview & device pickers never error.
  await page.addInitScript(() => {
    const fakeDevices = [
      { deviceId: "mic-1", kind: "audioinput", label: "Built-in Microphone", groupId: "g1" },
      { deviceId: "spk-1", kind: "audiooutput", label: "Studio Speakers", groupId: "g1" },
      { deviceId: "cam-1", kind: "videoinput", label: "FaceTime HD Camera", groupId: "g2" },
    ];
    const makeCanvasStream = () => {
      const canvas = document.createElement("canvas");
      canvas.width = 320;
      canvas.height = 240;
      const ctx = canvas.getContext("2d");
      if (ctx) {
        const grad = ctx.createLinearGradient(0, 0, 320, 240);
        grad.addColorStop(0, "#243b55");
        grad.addColorStop(1, "#141e30");
        ctx.fillStyle = grad;
        ctx.fillRect(0, 0, 320, 240);
        ctx.fillStyle = "#e2e8f0";
        ctx.beginPath();
        ctx.arc(160, 102, 34, 0, Math.PI * 2);
        ctx.fill();
        ctx.beginPath();
        ctx.arc(160, 198, 56, Math.PI, 0);
        ctx.fill();
      }
      return typeof canvas.captureStream === "function" ? canvas.captureStream(1) : new MediaStream();
    };
    const makeSilentAudioStream = () => {
      try {
        const AudioCtx = window.AudioContext || window.webkitAudioContext;
        if (AudioCtx) {
          const ctx = new AudioCtx();
          const dest = ctx.createMediaStreamDestination();
          const osc = ctx.createOscillator();
          const gain = ctx.createGain();
          gain.gain.value = 0;
          osc.connect(gain);
          gain.connect(dest);
          osc.start();
          return dest.stream;
        }
      } catch {}
      return new MediaStream();
    };
    const mediaDevices = {
      enumerateDevices: async () => fakeDevices,
      getUserMedia: async (constraints) => {
        if (constraints && constraints.video) return makeCanvasStream();
        if (constraints && constraints.audio) return makeSilentAudioStream();
        return new MediaStream();
      },
      addEventListener() {},
      removeEventListener() {},
    };
    Object.defineProperty(navigator, "mediaDevices", { configurable: true, value: mediaDevices });
  });

  await page.route("**/v1/accounts/*/calls/current", (route) =>
    route.fulfill({
      json: {
        capabilities: CALL_SCENE_CAPABILITIES,
        availability,
        currentOffer,
        currentPendingOffer: null,
        currentCall,
        audioFormat: CALL_SCENE_AUDIO_FORMAT,
        videoCapabilities: {
          sendCodecs: ["jpeg"],
          receiveCodecs: ["jpeg"],
          maxWidth: 640,
          maxHeight: 480,
          maxFps: 15,
        },
        conferenceInvitations,
      },
    }),
  );

  await page.route("**/v1/accounts/*/calls/tickets", (route) => {
    const body = route.request().postDataJSON();
    return route.fulfill({
      json: {
        ticket,
        expiresAt: 1700003600,
        expiresInSeconds: 20,
        socket: body.socket,
        callId: body.callId ?? null,
      },
    });
  });

  await page.routeWebSocket(/\/v1\/accounts\/[^/]+\/calls\/socket(?:\?.*)?$/, (ws) => {
    controlWs = ws;
    ws.onMessage((raw) => {
      const msg = JSON.parse(String(raw));
      if (msg.type === "call.hello") {
        ws.send(
          JSON.stringify({
            type: "hello",
            protocolVersion: 3,
            clientId: "scene-client",
            capabilities: CALL_SCENE_CAPABILITIES,
            availability,
            currentOffer,
            currentPendingOffer: null,
            currentCall,
            audioFormat: CALL_SCENE_AUDIO_FORMAT,
            videoCapabilities: {
              sendCodecs: ["jpeg"],
              receiveCodecs: ["jpeg"],
              maxWidth: 640,
              maxHeight: 480,
              maxFps: 15,
            },
            conferenceInvitations,
          }),
        );
      } else if (msg.type === "call.ready") {
        ws.send(
          JSON.stringify({
            type: "command.result",
            requestId: msg.requestId,
            status: "accepted",
            callId: null,
            ownerToken: null,
            code: null,
          }),
        );
      } else if (msg.type === "call.dial") {
        const next = msg.target.kind === "conference"
          ? onConferenceStart?.(msg)
          : onDial?.(msg);
        const callId = next?.callId ?? "scene-call-1";
        ws.send(
          JSON.stringify({
            type: "command.result",
            requestId: msg.requestId,
            status: "accepted",
            callId,
            ownerToken: "scene-owner-token",
            code: null,
          }),
        );
        if (next) {
          ws.send(
            JSON.stringify({
              type: "calls.availability",
              availability: { busy: true, ownedByThisClient: true },
            }),
          );
          // Match the real daemon: emit dialing first, then connected so media attaches on connected.
          ws.send(
            JSON.stringify({
              type: "call.state",
              call: { ...next, revision: 1, state: "dialing" },
            }),
          );
          setTimeout(() => {
            ws.send(JSON.stringify({ type: "call.state", call: next }));
            // Only conferences emit control-socket track.added; direct calls deliver tracks via media.ready.
            if (next.kind === "conference") {
              for (const tr of videoTracks) {
                ws.send(JSON.stringify({ type: "track.added", callId, track: tr }));
              }
            }
          }, 10);
        }
      } else if (msg.type === "call.answer") {
        const next = onAnswer?.(msg);
        ws.send(
          JSON.stringify({
            type: "command.result",
            requestId: msg.requestId,
            status: "accepted",
            callId: msg.callId,
            ownerToken: "scene-owner-token",
            code: null,
          }),
        );
        if (next) {
          ws.send(
            JSON.stringify({
              type: "calls.availability",
              availability: { busy: true, ownedByThisClient: true },
            }),
          );
          ws.send(JSON.stringify({ type: "call.state", call: { ...next, revision: 1, state: "connecting" } }));
          setTimeout(() => {
            ws.send(JSON.stringify({ type: "call.state", call: next }));
          }, 10);
        }
      } else if (msg.type === "call.mute" || msg.type === "call.camera") {
        ws.send(
          JSON.stringify({
            type: "command.result",
            requestId: msg.requestId,
            status: "accepted",
            callId: msg.callId,
            ownerToken: null,
            code: null,
          }),
        );
      }
    });
  });

  await page.routeWebSocket(/\/v1\/accounts\/[^/]+\/calls\/[^/]+\/media(?:\?.*)?$/, (ws) => {
    ws.onMessage((raw) => {
      if (typeof raw !== "string") return;
      const msg = JSON.parse(raw);
      if (msg.type === "media.attach") {
        ws.send(
          JSON.stringify({
            type: "media.ready",
            protocolVersion: 3,
            sendTracks: [
              { id: 1, generation: 1, media: "audio", direction: "send", format: CALL_SCENE_AUDIO_FORMAT },
              {
                id: 2,
                generation: 1,
                media: "video",
                direction: "send",
                format: { codec: "jpeg", mode: "transcoded", maxWidth: 640, maxHeight: 480, maxFps: 15 },
                active: true,
              },
            ],
            receiveTracks: [
              { id: 10, generation: 1, media: "audio", direction: "receive", format: CALL_SCENE_AUDIO_FORMAT },
              ...videoTracks,
            ],
          }),
        );
        for (const frame of mediaFrames) {
          ws.send(frame);
        }
      }
    });
  });

  return {
    sendCallState(call) {
      controlWs?.send(JSON.stringify({ type: "call.state", call }));
    },
  };
}

async function expectConsistentHeaderActionGaps(page, expect) {
  const buttons = page.locator(".chat-header .header-actions .icon-btn");
  await expect(buttons).toHaveCount(4);
  const gaps = await buttons.evaluateAll((elements) => {
    const rects = elements.map((el) => el.getBoundingClientRect());
    return rects.slice(1).map((rect, index) => Math.round(rect.left - rects[index].right));
  });
  expect(gaps).toHaveLength(3);
  expect(gaps[0]).toBeGreaterThan(0);
  expect(gaps).toEqual([gaps[2], gaps[2], gaps[2]]);
}

/** Replace a chat's messages with read-only summary messages, oldest first. */
async function routeSummaryMessages(page, summaryMessages) {
  await page.route(/\/threads\/[^/]+\/messages(?:\?.*)?$/, async (route) => {
    const response = await route.fetch();
    const body = await response.json();
    const template = body.items?.[0];
    if (!template) return route.fulfill({ response, json: body });
    const baseMs = Date.parse("2023-11-14T10:00:00.000Z");
    const items = summaryMessages
      .map((item, idx) => ({
        ...template,
        ...item,
        createdAt: new Date(baseMs + idx * 60_000).toISOString(),
        serverId: String(990200 + idx),
        quote: item.quote ?? null,
        link: null,
        location: undefined,
        recall: undefined,
        media: [],
      }))
      .reverse();
    await route.fulfill({ response, json: { ...body, items } });
  });
}

scenes.push(
  {
    name: "call-incoming-offer",
    route: "chat",
    description: "An incoming video call toast above a direct conversation with Answer video, Audio only, Decline and ringtone mute.",
    viewports: ["desktop", "narrow"],
    setup: standardWorld,
    target: (world) => ({ account: ACCOUNT.id, thread: world.mei }),
    prepare: async ({ page }) => {
      await prepareCallScene(page, {
        currentOffer: {
          callId: "offer-scene-1",
          revision: 1,
          kind: "direct",
          callType: "video",
          callerId: "sim_mei",
        },
      });
    },
    ready: async ({ page, expect }) => {
      await expect(page.getByRole("region", { name: "Incoming call from Mei Chen" })).toBeVisible();
      await expect(page.getByRole("button", { name: "Answer video" })).toBeVisible();
      await expect(page.getByRole("button", { name: "Audio only" })).toBeVisible();
      await expectConsistentHeaderActionGaps(page, expect);
    },
  },
  {
    name: "call-voice-strip",
    route: "chat",
    description: "An active direct voice call docked in the compact voice strip above the conversation with a live sidebar badge.",
    viewports: ["desktop", "compact"],
    setup: standardWorld,
    target: (world) => ({ account: ACCOUNT.id, thread: world.mei }),
    prepare: async ({ page }) => {
      await prepareCallScene(page, {
        onDial: () => ({
          callId: "voice-scene-1",
          revision: 2,
          kind: "direct",
          callType: "voice",
          direction: "outgoing",
          state: "connected",
          ownedByThisClient: true,
          controls: [],
        }),
      });
    },
    ready: async ({ page, expect }) => {
      await expect(page.getByRole("button", { name: "Voice call", exact: true })).toBeEnabled();
      await expectConsistentHeaderActionGaps(page, expect);
    },
    actions: async ({ page, expect }) => {
      await page.getByRole("button", { name: "Voice call", exact: true }).click();
      const strip = page.getByRole("region", { name: "Active voice call" });
      await expect(strip).toBeVisible();
      await expect(strip.getByText("00:00")).toBeVisible();
    },
  },
  {
    name: "call-video-ringing",
    route: "chat",
    description: "An outgoing direct video call while ringing showing full-stage mirrored self-view behind the peer status card, preview-only notice, and enabled camera toggle.",
    viewports: ["desktop", "narrow"],
    setup: standardWorld,
    target: (world) => ({ account: ACCOUNT.id, thread: world.mei }),
    prepare: async ({ page }) => {
      await prepareCallScene(page, {
        onDial: () => ({
          callId: "video-ringing-scene-1",
          revision: 2,
          kind: "direct",
          callType: "video",
          direction: "outgoing",
          state: "ringing",
          ownedByThisClient: true,
          controls: [],
        }),
      });
    },
    ready: async ({ page, expect }) => {
      await expect(page.getByRole("button", { name: "Video call", exact: true })).toBeEnabled();
    },
    actions: async ({ page, expect }) => {
      await page.getByRole("button", { name: "Video call", exact: true }).click();
      await expect(page.getByRole("dialog", { name: "Video call with Mei Chen" })).toBeVisible();
      await page.getByRole("button", { name: "Start video call" }).click();
      const stage = page.getByRole("region", { name: "Call with Mei Chen" });
      await expect(stage).toBeVisible();
      await expect(stage.locator(".call-direct-stage.is-ringing-self-view")).toBeVisible();
      await expect(stage.getByText("Preview only · not sent until connected")).toBeVisible();
      await expect(stage.getByRole("button", { name: "Camera on" })).toBeEnabled();
      await expect
        .poll(() => stage.locator("video.call-local-video").evaluate((v) => v.readyState))
        .toBeGreaterThanOrEqual(2);
    },
  },
  {
    name: "call-video-theater",
    route: "chat",
    description: "An active direct video call filling the full-app stage with decoded remote video, draggable corner self-view, floating controls and Pop out action.",
    viewports: ["desktop", "narrow"],
    setup: standardWorld,
    target: (world) => ({ account: ACCOUNT.id, thread: world.mei }),
    prepare: async ({ page }) => {
      const cover = await readFile(new URL("../../../docs/demo/gallery/fixtures/media/afternoon-walk.jpg", import.meta.url));
      const remoteTrack = {
        id: 21,
        generation: 1,
        media: "video",
        direction: "receive",
        participantId: "p-mei",
        format: { codec: "jpeg", mode: "transcoded", maxWidth: 640, maxHeight: 480, maxFps: 15 },
        active: true,
      };
      await prepareCallScene(page, {
        videoTracks: [remoteTrack],
        mediaFrames: [encodeWxcmJpeg(21, 1, cover)],
        onDial: () => ({
          callId: "video-scene-1",
          revision: 2,
          kind: "direct",
          callType: "video",
          direction: "outgoing",
          state: "connected",
          ownedByThisClient: true,
          controls: [],
        }),
      });
    },
    ready: async ({ page, expect }) => {
      await expect(page.getByRole("button", { name: "Video call", exact: true })).toBeEnabled();
    },
    actions: async ({ page, expect }) => {
      await page.getByRole("button", { name: "Video call", exact: true }).click();
      await expect(page.getByRole("dialog", { name: "Video call with Mei Chen" })).toBeVisible();
      await page.getByRole("button", { name: "Start video call" }).click();
      const stage = page.getByRole("region", { name: "Call with Mei Chen" });
      await expect(stage).toBeVisible();
      await expect(stage.getByRole("button", { name: "Pop out" })).toBeVisible();
      await expect(stage.getByRole("button", { name: "Chat" })).toBeVisible();
      await expect(stage.locator("canvas.call-video-canvas")).toBeVisible();
      await expect
        .poll(() => stage.locator("canvas.call-video-canvas").evaluate((el) => el.width))
        .toBeGreaterThan(0);
      await expect
        .poll(() => stage.locator("video.call-local-video").evaluate((v) => v.readyState))
        .toBeGreaterThanOrEqual(2);
      const box = await stage.boundingBox();
      const vp = page.viewportSize();
      expect(box?.width).toBe(vp?.width);
      expect(box?.height).toBe(vp?.height);
    },
  },
  {
    name: "call-video-split-chat",
    route: "chat",
    description: "An active direct video call in the full-app stage paired with the real conversation pane and a resizable split divider.",
    viewports: ["desktop", "narrow"],
    setup: standardWorld,
    target: (world) => ({ account: ACCOUNT.id, thread: world.mei }),
    prepare: async ({ page }) => {
      const cover = await readFile(new URL("../../../docs/demo/gallery/fixtures/media/afternoon-walk.jpg", import.meta.url));
      const remoteTrack = {
        id: 22,
        generation: 1,
        media: "video",
        direction: "receive",
        participantId: "p-mei",
        format: { codec: "jpeg", mode: "transcoded", maxWidth: 640, maxHeight: 480, maxFps: 15 },
        active: true,
      };
      await prepareCallScene(page, {
        videoTracks: [remoteTrack],
        mediaFrames: [encodeWxcmJpeg(22, 1, cover)],
        onDial: () => ({
          callId: "video-split-1",
          revision: 2,
          kind: "direct",
          callType: "video",
          direction: "outgoing",
          state: "connected",
          ownedByThisClient: true,
          controls: [],
        }),
      });
    },
    ready: async ({ page, expect }) => {
      await expect(page.getByRole("button", { name: "Video call", exact: true })).toBeEnabled();
    },
    actions: async ({ page, expect }) => {
      await page.getByRole("button", { name: "Video call", exact: true }).click();
      await page.getByRole("button", { name: "Start video call" }).click();
      const stage = page.getByRole("region", { name: "Call with Mei Chen" });
      await expect(stage).toBeVisible();
      await expect
        .poll(() => stage.locator("canvas.call-video-canvas").evaluate((el) => el.width))
        .toBeGreaterThan(0);
      await stage.getByRole("button", { name: "Chat" }).click();
      await expect(page.getByRole("region", { name: "Conversation" })).toBeVisible();
      await expect(page.getByRole("button", { name: "Close chat" })).toBeVisible();
    },
  },
  {
    name: "call-video-popout",
    route: "chat",
    description: "A popped-out resizable video call floating over another conversation with a live Return chip in the header.",
    viewports: ["desktop", "narrow"],
    setup: standardWorld,
    target: (world) => ({ account: ACCOUNT.id, thread: world.mei }),
    prepare: async ({ page }) => {
      const cover = await readFile(new URL("../../../docs/demo/gallery/fixtures/media/afternoon-walk.jpg", import.meta.url));
      const remoteTrack = {
        id: 23,
        generation: 1,
        media: "video",
        direction: "receive",
        participantId: "p-mei",
        format: { codec: "jpeg", mode: "transcoded", maxWidth: 640, maxHeight: 480, maxFps: 15 },
        active: true,
      };
      await prepareCallScene(page, {
        videoTracks: [remoteTrack],
        mediaFrames: [encodeWxcmJpeg(23, 1, cover)],
        onDial: () => ({
          callId: "video-popout-1",
          revision: 2,
          kind: "direct",
          callType: "video",
          direction: "outgoing",
          state: "connected",
          ownedByThisClient: true,
          controls: [],
        }),
      });
    },
    ready: async ({ page, expect }) => {
      await expect(page.getByRole("button", { name: "Video call", exact: true })).toBeEnabled();
    },
    actions: async ({ page, expect }) => {
      await page.getByRole("button", { name: "Video call", exact: true }).click();
      await page.getByRole("button", { name: "Start video call" }).click();
      const stage = page.getByRole("region", { name: "Call with Mei Chen" });
      await expect(stage).toBeVisible();
      await expect
        .poll(() => stage.locator("canvas.call-video-canvas").evaluate((el) => el.width))
        .toBeGreaterThan(0);
      await stage.getByRole("button", { name: "Pop out" }).click();
      const popout = page.getByRole("region", { name: "Active call with Mei Chen" });
      await expect(popout).toBeVisible();
      await expect(popout.getByRole("slider", { name: "Resize popped-out call" })).toBeVisible();
      const backBtn = page.getByRole("button", { name: "Back to conversations" });
      if (await backBtn.isVisible()) {
        await backBtn.click();
      }
      await page.getByRole("button", { name: /Daniel Park/ }).click();
      await expect(page.getByRole("heading", { name: "Daniel Park" })).toBeVisible();
      await expect(popout).toBeVisible();
      await expect
        .poll(() => popout.locator("canvas.call-video-canvas").evaluate((el) => el.width))
        .toBeGreaterThan(0);
      await expect(page.getByRole("button", { name: /Mei Chen ·/ })).toBeVisible();
    },
  },
  {
    name: "call-conference-grid",
    route: "chat",
    description: "An active group video conference filling the full-app stage with multi-participant tiles, mute/unknown indicators and Invite action.",
    viewports: ["desktop"],
    setup: standardWorld,
    target: (world) => ({ account: ACCOUNT.id, thread: world.group }),
    prepare: async ({ page }) => {
      const cover = await readFile(new URL("../../../docs/demo/gallery/fixtures/media/afternoon-walk.jpg", import.meta.url));
      const remoteTrack = {
        id: 31,
        generation: 1,
        media: "video",
        direction: "receive",
        participantId: "p-mei",
        format: { codec: "jpeg", mode: "transcoded", maxWidth: 640, maxHeight: 480, maxFps: 15 },
        active: true,
      };
      await prepareCallScene(page, {
        videoTracks: [remoteTrack],
        mediaFrames: [encodeWxcmJpeg(31, 1, cover)],
        onConferenceStart: (msg) => ({
          callId: "conf-scene-1",
          revision: 2,
          kind: "conference",
          callType: "video",
          direction: "outgoing",
          state: "connected",
          ownedByThisClient: true,
          groupId: msg.target.groupId,
          participants: [
            { participantId: "p-self", contactId: "sim_main", membership: "joined", microphoneEnabled: true, cameraEnabled: true },
            { participantId: "p-mei", contactId: "sim_mei", membership: "joined", microphoneEnabled: true, cameraEnabled: true },
            { participantId: "p-daniel", contactId: "sim_daniel", membership: "joined", microphoneEnabled: false, cameraEnabled: false },
            { participantId: "p-guest", contactId: "sim_guest", membership: "invited" },
          ],
          controls: [],
        }),
      });
    },
    ready: async ({ page, expect }) => {
      await expect(page.getByRole("button", { name: "Start group video call" })).toBeEnabled();
    },
    actions: async ({ page, expect }) => {
      await page.getByRole("button", { name: "Start group video call" }).click();
      const picker = page.getByRole("dialog", { name: "Call Weekend trip" });
      await expect(picker).toBeVisible();
      await picker.getByRole("checkbox", { name: "Select Mei Chen" }).check();
      await picker.getByRole("checkbox", { name: "Select Daniel Park" }).check();
      await picker.getByRole("button", { name: "Start group video call" }).click();
      const stage = page.getByRole("region", { name: "Call with Weekend trip" });
      await expect(stage).toBeVisible();
      await expect(stage.locator(".call-tile")).toHaveCount(4);
      await expect(stage.locator(".call-self-view")).toHaveCount(0);
      await expect(stage.getByRole("button", { name: "Invite people" })).toBeVisible();
      await expect(stage.locator("canvas.call-video-canvas")).toBeVisible();
      await expect
        .poll(() => stage.locator("canvas.call-video-canvas").evaluate((el) => el.width))
        .toBeGreaterThan(0);
      await expect
        .poll(() => stage.locator(".call-tile.is-self video.call-local-video").evaluate((v) => v.readyState))
        .toBeGreaterThanOrEqual(2);
    },
  },
  {
    name: "call-group-picker",
    route: "chat",
    description: "A group chat with an active conference join bar below the header and the group call invitee picker modal open.",
    viewports: ["desktop"],
    setup: standardWorld,
    target: (world) => ({ account: ACCOUNT.id, thread: world.group }),
    prepare: async ({ page, world }) => {
      await prepareCallScene(page, {
        conferenceInvitations: [
          {
            invitationId: "inv-scene-1",
            revision: 1,
            groupId: world.group,
            callerId: "sim_mei",
          },
        ],
      });
    },
    ready: async ({ page, expect }) => {
      await expect(page.getByRole("region", { name: "Group call in progress" })).toBeVisible();
      await expect(page.getByRole("button", { name: "Join audio" })).toBeVisible();
    },
    actions: async ({ page, expect }) => {
      await page.getByRole("button", { name: "Start group voice call" }).click();
      const picker = page.getByRole("dialog", { name: "Call Weekend trip" });
      await expect(picker).toBeVisible();
      await picker.getByRole("checkbox", { name: "Select Mei Chen" }).check();
    },
  },
  {
    name: "call-passive-observer",
    route: "chat",
    description: "A direct chat while another client owns an active call on the account, showing the passive notice and disabled call buttons.",
    viewports: ["desktop"],
    setup: standardWorld,
    target: (world) => ({ account: ACCOUNT.id, thread: world.mei }),
    prepare: async ({ page }) => {
      await prepareCallScene(page, {
        availability: { busy: true, ownedByThisClient: false },
      });
    },
    ready: async ({ page, expect }) => {
      await expect(page.getByText("Call active in another client")).toBeVisible();
      await expect(page.getByRole("button", { name: "Voice call", exact: true })).toBeDisabled();
      await expect(page.getByRole("button", { name: "Video call", exact: true })).toBeDisabled();
    },
  },
  {
    name: "support-prompt",
    route: "chat",
    description: "The top-right check-in card over a direct chat asking whether the user is enjoying Agent WeChat.",
    viewports: ["desktop", "narrow"],
    setup: standardWorld,
    target: (world) => ({ account: ACCOUNT.id, thread: world.mei }),
    prepare: async ({ page }) => {
      await page.addInitScript(() => {
        globalThis.__agentWechatSupportPromptPreview = "ask";
      });
    },
    ready: async ({ page, expect }) => {
      await expect(page.getByRole("region", { name: "Feedback and support" })).toBeVisible();
      await expect(page.getByText("Enjoying Agent WeChat?")).toBeVisible();
    },
  },
  {
    name: "support-prompt-star",
    route: "chat",
    description: "The positive follow-up step inviting the user to star Agent WeChat on GitHub or mark it as already starred.",
    viewports: ["desktop", "narrow"],
    setup: standardWorld,
    target: (world) => ({ account: ACCOUNT.id, thread: world.mei }),
    prepare: async ({ page }) => {
      await page.addInitScript(() => {
        globalThis.__agentWechatSupportPromptPreview = "ask";
      });
    },
    ready: async ({ page, expect }) => {
      await expect(page.getByRole("button", { name: "Yes, it’s great" })).toBeVisible();
    },
    actions: async ({ page, expect }) => {
      await page.getByRole("button", { name: "Yes, it’s great" }).click();
      await expect(page.getByRole("link", { name: "Star on GitHub" })).toBeVisible();
    },
  },
  {
    name: "support-prompt-issue",
    route: "chat",
    description: "The issue follow-up step linking to a GitHub bug report pre-filled with app version and platform.",
    viewports: ["desktop"],
    setup: standardWorld,
    target: (world) => ({ account: ACCOUNT.id, thread: world.mei }),
    prepare: async ({ page }) => {
      await page.addInitScript(() => {
        globalThis.__agentWechatSupportPromptPreview = "ask";
      });
    },
    ready: async ({ page, expect }) => {
      await expect(page.getByRole("button", { name: "Needs work" })).toBeVisible();
    },
    actions: async ({ page, expect }) => {
      await page.getByRole("button", { name: "Needs work" }).click();
      await expect(page.getByRole("link", { name: "Open GitHub Issue" })).toBeVisible();
    },
  },
  {
    name: "message-summaries",
    route: "chat",
    description: "Typed read-only message summary cards (payments, contact cards, call records, Mini Program, note, Channels Live, notices) with localized thread and quote previews.",
    viewports: ["desktop", "narrow"],
    setup: standardWorld,
    target: (world) => ({ account: ACCOUNT.id, thread: world.mei }),
    prepare: async ({ page, world }) => {
      const summaryMessages = [
        {
          id: "scene-sum-transfer-accepted",
          type: 49,
          appMessageType: 2000,
          direction: "outgoing",
          senderId: "sim_self",
          body: "[Transfer]\n¥0.01 · Accepted",
          summary: { kind: "transfer", status: "accepted", amountText: "¥0.01", isGroup: false },
        },
        {
          id: "scene-sum-splitbill",
          type: 49,
          appMessageType: 2001,
          direction: "incoming",
          senderId: world.mei,
          body: "[Split Bill]\nTeam dinner",
          summary: { kind: "split_bill", title: "Team dinner", involvement: "payer" },
        },
        {
          id: "scene-sum-card-oa",
          type: 42,
          direction: "incoming",
          senderId: world.mei,
          body: "[Shared contact]\nWeChat Team",
          summary: { kind: "contact_card", cardKind: "official_account", nickname: "WeChat Team", username: "gh_example", verified: true, certInfo: "Official support updates" },
        },
        {
          id: "scene-sum-call-voice",
          type: 50,
          direction: "incoming",
          senderId: world.mei,
          body: "[Voice call]\nCall canceled by other user",
          summary: { kind: "call", media: "voice", outcome: "canceled_by_peer" },
        },
        {
          id: "scene-sum-note",
          type: 49,
          appMessageType: 24,
          direction: "incoming",
          senderId: world.mei,
          body: "[Note]\nWeekend packing list",
          summary: { kind: "note", title: "Weekend packing list", excerpt: "Passport, charger, rain jacket" },
        },
        {
          id: "scene-sum-live",
          type: 49,
          appMessageType: 63,
          direction: "incoming",
          senderId: world.mei,
          body: "[Channels Live]\nStudio Live\nEvening acoustic session",
          summary: { kind: "channels_live", hostName: "Studio Live", title: "Evening acoustic session" },
        },
        {
          id: "scene-sum-transfer-pending",
          type: 49,
          appMessageType: 2000,
          direction: "incoming",
          senderId: world.mei,
          body: "[Transfer]\n¥0.01 · Pending\nLunch split",
          summary: { kind: "transfer", status: "pending", amountText: "¥0.01", memo: "Lunch split", isGroup: false },
        },
        {
          id: "scene-sum-redpacket",
          type: 49,
          appMessageType: 2001,
          direction: "incoming",
          senderId: world.mei,
          body: "[Red Packet]\nBest wishes!",
          summary: { kind: "red_packet", scene: "ordinary", status: "unknown", greeting: "Best wishes!" },
        },
        {
          id: "scene-sum-card-wecom",
          type: 66,
          direction: "incoming",
          senderId: world.mei,
          body: "[Shared contact]\nChen Wei",
          summary: { kind: "contact_card", cardKind: "wecom", nickname: "Chen Wei", username: "chenwei@openim", organization: "Acme Corp" },
        },
        {
          id: "scene-sum-card-personal",
          type: 42,
          direction: "incoming",
          senderId: world.mei,
          body: "[Shared contact]\nDaniel Park",
          summary: {
            kind: "contact_card",
            cardKind: "personal",
            nickname: "Daniel Park",
            username: world.daniel,
            alias: "daniel.park",
            contactId: world.daniel,
            avatarAvailable: true,
          },
        },
        {
          id: "scene-sum-call-video",
          type: 50,
          direction: "outgoing",
          senderId: "sim_self",
          body: "[Video call]\nDuration 02:14",
          summary: { kind: "call", media: "video", outcome: "connected", durationSeconds: 134 },
        },
        {
          id: "scene-sum-miniprogram",
          type: 49,
          appMessageType: 33,
          direction: "incoming",
          senderId: world.mei,
          body: "[Mini Program]\nCoffee Express\nGroup order: Iced Oat Latte",
          summary: { kind: "mini_program", appName: "Coffee Express", title: "Group order: Iced Oat Latte", description: "Tap on your phone to join", isProfileCard: false },
        },
        {
          id: "scene-sum-quote",
          type: 49,
          appMessageType: 57,
          direction: "outgoing",
          senderId: "sim_self",
          body: "Got the transfer, thanks!",
          quote: {
            serverId: "990100",
            type: 49,
            appMessageType: 2000,
            state: "embedded",
            senderId: world.mei,
            direction: "incoming",
            embeddedText: "[Transfer]\n¥0.01 · Pending",
            embeddedSummary: { kind: "transfer", status: "pending", amountText: "¥0.01", memo: "Lunch split", isGroup: false },
            embeddedImage: false,
          },
        },
      ];
      const patchThread = (thread, idx) =>
        thread.id === world.mei
          ? {
              ...thread,
              lastMessage: {
                ...thread.lastMessage,
                type: 49,
                direction: "incoming",
                text: "[Transfer] ¥0.01 · Pending",
                summary: { kind: "transfer", status: "pending", amountText: "¥0.01", memo: "Lunch split", isGroup: false },
              },
            }
          : idx === 1 && thread.lastMessage
          ? {
              ...thread,
              lastMessage: {
                ...thread.lastMessage,
                type: 50,
                direction: "incoming",
                text: "Video call",
                summary: { kind: "call", media: "video", outcome: "connected", durationSeconds: 134 },
              },
            }
          : thread;
      await page.route(/\/threads(?:\?.*)?$/, async (route) => {
        const response = await route.fetch();
        const body = await response.json();
        const items = (body.items ?? []).map((thread, idx) => patchThread(thread, idx));
        await route.fulfill({ response, json: { ...body, items } });
      });
      await page.route(/\/threads\/[^/]+(?:\?.*)?$/, async (route) => {
        const response = await route.fetch();
        if (!response.ok()) return route.fulfill({ response });
        const body = await response.json();
        await route.fulfill({ response, json: body?.id ? patchThread(body, -1) : body });
      });
      await routeSummaryMessages(page, summaryMessages);
    },
    ready: async ({ page, expect }) => {
      await expect(page.getByText("Got the transfer, thanks!")).toBeVisible();
      await expect(page.locator(".summary-transfer")).toHaveCount(3);
      await expect(page.locator(".summary-redpacket")).toHaveCount(1);
      await expect(page.locator(".summary-contact-card")).toHaveCount(3);
      await expect(page.locator(".summary-call")).toHaveCount(2);
      const cardAvatarBox = await page.locator(".summary-contact-card .summary-contact-avatar").first().evaluate((wrap) => {
        const avatar = wrap.querySelector(".avatar");
        const w = wrap.getBoundingClientRect();
        const a = avatar?.getBoundingClientRect();
        return a ? { width: Math.round(a.width), height: Math.round(a.height), topDelta: Math.round(Math.abs(a.top - w.top)) } : null;
      });
      expect(cardAvatarBox).toEqual({ width: 38, height: 38, topDelta: 0 });
    },
  },
  {
    name: "message-summaries-expired",
    route: "chat",
    description: "An expired transfer and an expired red packet, with the payer's expiry notice.",
    viewports: ["desktop"],
    setup: standardWorld,
    target: (world) => ({ account: ACCOUNT.id, thread: world.mei }),
    prepare: async ({ page, world }) => {
      await routeSummaryMessages(page, [
        {
          id: "scene-sum-transfer-expired",
          type: 49,
          appMessageType: 2000,
          direction: "outgoing",
          senderId: "sim_self",
          body: "[Transfer]\n¥0.02 · Expired",
          summary: { kind: "transfer", status: "expired", amountText: "¥0.02", isGroup: false },
        },
        {
          id: "scene-sum-redpacket-expired",
          type: 49,
          appMessageType: 2001,
          direction: "incoming",
          senderId: world.mei,
          body: "[Red Packet]\nHappy Friday!",
          summary: { kind: "red_packet", scene: "ordinary", status: "expired", greeting: "Happy Friday!" },
        },
        {
          id: "scene-sum-expired-notice",
          type: 10000,
          direction: null,
          senderId: null,
          body: "Your transfer wasn't accepted within 24 hours and has expired",
        },
      ]);
    },
    ready: async ({ page, expect }) => {
      await expect(page.locator(".summary-transfer.is-settled")).toHaveCount(1);
      await expect(page.locator(".summary-redpacket.is-settled")).toHaveCount(1);
      await expect(page.getByText("has expired")).toBeVisible();
    },
  },
  {
    name: "contact-card-detail",
    route: "chat",
    description: "Contact detail dialog opened from an unsaved personal contact card with Add contact action.",
    viewports: ["desktop"],
    setup: standardWorld,
    target: (world) => ({ account: ACCOUNT.id, thread: world.mei }),
    prepare: async ({ page, world }) => {
      const avatar = await readFile(new URL("./fixtures/channels-cover.jpg", import.meta.url));
      await page.route(/\/messages\/scene-card-stranger\/card-avatar(?:\?.*)?$/, (route) =>
        route.fulfill({ body: avatar, contentType: "image/jpeg" }),
      );
      const cardMessage = {
        id: "scene-card-stranger",
        type: 42,
        direction: "incoming",
        senderId: world.mei,
        body: "[Shared contact]\nLin Mei",
        summary: {
          kind: "contact_card",
          cardKind: "personal",
          nickname: "Lin Mei",
          region: "San Francisco, California",
          avatarAvailable: true,
          recipientRef: "scene-card-recipient-ref",
        },
      };
      await routeSummaryMessages(page, [cardMessage]);
    },
    ready: async ({ page, expect }) => {
      await expect(page.locator(".summary-contact-card")).toHaveCount(1);
      await expect(page.locator(".summary-contact-card .summary-contact-avatar .avatar img")).toBeVisible();
    },
    actions: async ({ page, expect }) => {
      const avatarBox = await page.locator(".summary-contact-card .summary-contact-avatar").evaluate((wrap) => {
        const inner = wrap.querySelector(".avatar");
        const w = wrap.getBoundingClientRect();
        const a = inner?.getBoundingClientRect();
        return a ? { width: Math.round(a.width), height: Math.round(a.height), topDelta: Math.round(Math.abs(a.top - w.top)) } : null;
      });
      expect(avatarBox).toEqual({ width: 38, height: 38, topDelta: 0 });
      await page.locator(".summary-contact-card").click();
      const dialog = page.getByRole("dialog", { name: "Contact details" });
      await expect(dialog).toBeVisible();
      await expect(dialog.getByRole("button", { name: "Add contact" })).toBeVisible();
    },
  },
  {
    name: "contact-card-picker",
    route: "chat",
    description: "Composer contact card picker popover showing My contact card and saved contacts.",
    viewports: ["desktop"],
    setup: standardWorld,
    target: (world) => ({ account: ACCOUNT.id, thread: world.mei }),
    ready: async ({ page, expect }) => {
      await expect(page.getByRole("button", { name: "Share contact card" })).toBeEnabled();
    },
    actions: async ({ page, expect }) => {
      await page.getByRole("button", { name: "Share contact card" }).click();
      const picker = page.getByRole("dialog", { name: "Share a contact card" });
      await expect(picker).toBeVisible();
      await expect(picker.getByText("Share your own card")).toBeVisible();
    },
  },
  {
    name: "forward-dialog",
    route: "chat",
    description: "Forward messages dialog opened from a message's hover toolbar showing preview, destination picker, and Leave a message input.",
    viewports: ["desktop"],
    setup: standardWorld,
    target: (world) => ({ account: ACCOUNT.id, thread: world.mei }),
    ready: async ({ page, expect, world }) => {
      const targetMsg = page.locator(`article[data-message-id="${world.booked}"]`);
      await expect(targetMsg).toBeVisible();
      await expect(targetMsg.getByRole("button", { name: "Forward" })).toBeAttached();
    },
    actions: async ({ page, expect, world }) => {
      const targetMsg = page.locator(`article[data-message-id="${world.booked}"]`);
      await targetMsg.hover();
      await targetMsg.getByRole("button", { name: "Forward" }).click();
      const dialog = page.getByRole("dialog", { name: "Forward messages" });
      await expect(dialog).toBeVisible();
      await dialog.getByRole("option", { name: /Daniel Park/ }).click();
      await expect(dialog.getByRole("button", { name: /Forward to Daniel Park/ })).toBeEnabled();
    },
  },
  {
    name: "forward-multiselect",
    route: "chat",
    description: "Multi-select batch forwarding mode with message checkboxes and bottom selection bar.",
    viewports: ["desktop"],
    setup: standardWorld,
    target: (world) => ({ account: ACCOUNT.id, thread: world.mei }),
    ready: async ({ page, expect, world }) => {
      const targetMsg = page.locator(`article[data-message-id="${world.booked}"]`);
      await expect(targetMsg).toBeVisible();
      await expect(targetMsg.getByRole("button", { name: "Forward" })).toBeAttached();
    },
    actions: async ({ page, expect, world }) => {
      const targetMsg = page.locator(`article[data-message-id="${world.booked}"]`);
      await targetMsg.hover();
      await targetMsg.locator('summary[aria-label="More message actions"]').click();
      await targetMsg.getByRole("button", { name: "Select messages" }).click();
      const secondRow = page.locator(".message-select-row", {
        hasText: "Are we still on for lunch tomorrow?",
      });
      await secondRow.getByRole("checkbox").click();
      const bar = page.getByRole("region", { name: "Message selection actions" });
      await expect(bar).toBeVisible();
      await expect(bar.getByText("2 messages selected")).toBeVisible();
      await expect(bar.getByRole("button", { name: "Combine and forward" })).toBeEnabled();
    },
  },
);
