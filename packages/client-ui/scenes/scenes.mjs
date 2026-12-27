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
import { accessKeysScenes } from "./access-keys-scenes.mjs";
import { appMessageScenes } from "./app-message-scenes.mjs";
import { articleScenes } from "./article-scenes.mjs";
import { CRASHED_HUB_SETTINGS, LEFTOVER_HUB_SETTINGS, OFFICIAL_CONFLICT_HUB_SETTINGS, STOPPED_HUB_SETTINGS, desktopBridge } from "./desktop.mjs";
import { readFile } from "node:fs/promises";
import { callScenes, encodeWxcmJpeg, prepareCallScene } from "./call-scenes.mjs";
import { channelsScenes } from "./channels-scenes.mjs";
import { chatHistoryScenes } from "./chat-history-scenes.mjs";
import { clawbotScenes } from "./clawbot-scenes.mjs";
import { contactCardScenes } from "./contact-card-scenes.mjs";
import { contactDetailsScenes } from "./contact-details-scenes.mjs";
import { contactScenes } from "./contact-scenes.mjs";
import { downloadScenes } from "./download-scenes.mjs";
import { fileUploadScenes } from "./file-upload-scenes.mjs";
import { redPacketScenes } from "./red-packet-scenes.mjs";
import { remindersAndRecallScenes } from "./reminders-and-recall-scenes.mjs";
import { loginFaultScenes } from "./login-fault-scenes.mjs";
import { locationAndMiniProgramScenes } from "./location-and-miniprogram-scenes.mjs";
import { groupExtrasScenes } from "./group-extras-scenes.mjs";
import { groupManagementScenes } from "./group-management-scenes.mjs";
import { foldScenes } from "./fold-scenes.mjs";
import { favoritesScenes } from "./favorites-scenes.mjs";
import { markedUnreadScenes } from "./marked-unread-scenes.mjs";
import { mediaGroupScenes } from "./media-group-scenes.mjs";
import { mediaReplyScenes } from "./media-reply-scenes.mjs";
import { locationScenes } from "./location-scenes.mjs";
import { messageReadingScenes } from "./message-reading-scenes.mjs";
import { partialQuoteScenes } from "./partial-quote-scenes.mjs";
import { meScenes } from "./me-scenes.mjs";
import { momentsScenes } from "./moments-scenes.mjs";
import { officialAccountsScenes } from "./official-accounts-scenes.mjs";
import { omniSearchScenes } from "./omni-search-scenes.mjs";
import { expectNewestChatReadOnScreen, FIXED_TIME, assertLightboxCentered, expectDirectHeaderLayout, row, standardWorld, viewports } from "./shared.mjs";
import { patScenes } from "./pat-scenes.mjs";
import { historySearchScenes } from "./history-search-scenes.mjs";
import { inlineLinkScenes } from "./inline-link-scenes.mjs";
import { sendRetryScenes } from "./send-retry-scenes.mjs";
import { stickerScenes } from "./sticker-scenes.mjs";

export { FIXED_TIME, encodeWxcmJpeg, prepareCallScene, standardWorld, viewports };

/** Real media from the docs gallery, staged through the composer's own file input. */
const composerFiles = {
  "afternoon-walk.jpg": "image/jpeg",
  "afternoon-walk.mp4": "video/mp4",
  "launch-notes.txt": "text/plain",
};
async function stageComposerFiles(page, names) {
  await page.locator("input.attachment-input").setInputFiles(
    await Promise.all(
      names.map(async (name) => ({
        name,
        mimeType: composerFiles[name],
        buffer: await readFile(new URL(`../../../docs/demo/gallery/fixtures/media/${name}`, import.meta.url)),
      })),
    ),
  );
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
          ...common,
          kind: "send",
          state: "running",
          phase: "uploading",
          attempts: 1,
          cancelRequested: false,
          retryable: false,
          reason: null,
          assetId: null,
          sourceId: null,
          threadId: null,
          serverMessageId: null,
          completedBytes: 0,
          totalBytes: null,
          result: {},
          updatedAt: "1700000900",
          ...state,
        }
      : { ...common, destination: "sim_mei", state: "queued", clientId: "1", serverId: null, errorCode: null, ...state };
  };
  await page.route(/\/v1\/accounts\/[^/]+\/sends$/, (route) => {
    if (route.request().method() !== "POST") return route.continue();
    sends.push({ media: "kind" in route.request().postDataJSON(), state: states.shift() ?? {} });
    return route.fulfill({ status: 202, json: reply(String(sends.length - 1)) });
  });
  // The client polls media jobs at `media-jobs`; an unanswered poll would reach the simulator,
  // which doesn't know these IDs and answers not_found.
  await page.route(/\/v1\/accounts\/[^/]+\/(media-jobs|sends)\/\d+$/, (route) =>
    route.fulfill({ json: reply(new URL(route.request().url()).pathname.split("/").at(-1)) }),
  );
}
async function sendComposerFile(page, expect, name) {
  const before = await page.locator("[data-media-state]").count();
  await stageComposerFiles(page, [name]);
  await page.locator("button.send-btn").click();
  await expect(page.locator("[data-media-state]")).toHaveCount(before + 1);
}
async function expectScrolledToLatest(page, expect) {
  await expect(page.locator(".messages .media-frame.is-loading, .messages .media-frame-spinner")).toHaveCount(0);
  await expect
    .poll(() =>
      page.evaluate(() => {
        const imgs = [...document.querySelectorAll(".messages img")];
        return imgs.every((img) => img.complete && img.naturalWidth > 0);
      }),
    )
    .toBe(true);
  await expect(page.locator(".jump-to-latest")).toHaveAttribute("data-active", "false");
  await expect
    .poll(() =>
      page.evaluate(() => {
        const el = document.querySelector(".messages");
        if (!el) return Number.POSITIVE_INFINITY;
        return el.scrollHeight - el.scrollTop - el.clientHeight;
      }),
    )
    .toBeLessThanOrEqual(8);
}

async function sendComposerText(page, expect, text) {
  await page.getByRole("textbox", { name: "Message" }).fill(text);
  await page.locator("button.send-btn").click();
  await expect(page.locator("[data-send-state]").filter({ hasText: text })).toBeVisible();
}

/**
 * The sign-in code is random on every run; the countdown beside it is not. Masks
 * select by class, not text, so they also apply to the translated captures.
 */
const qr = (page) => [page.locator("img.login-qr")];
/** The hub address includes the port the scenes server happened to get. */
const hubAddress = (page) => [page.locator("#hub-address")];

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
  ...loginFaultScenes,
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
        route.fulfill({ status: 409, json: { error: { code: "operation_in_progress", retryable: false } } }),
      );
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
    actions: expectNewestChatReadOnScreen,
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
            id,
            peerId: id,
            accountId: ACCOUNT.id,
            displayName,
            unreadCount,
            kind: "direct",
            readStateVersion: "0",
            history: null,
            classification: { category: "business", namespace: "wechat", businessKind, businessType, openIm: null },
            lastMessage: { id: `${id}-1`, type: 1, text, senderId: id, senderName: displayName, direction: "incoming", createdAt: null },
          });
        }
        await route.fulfill({ response, json: threads });
      });
    },
    ready: async ({ page, expect }) => {
      for (const name of ["Mei Chen", "Daniel Park", "Weekend trip", "City Library", "Metro Alerts"]) await expect(row(page, name)).toBeVisible();
    },
    actions: async ({ page, expect }) => {
      const bar = page.getByRole("group", { name: "Conversation categories" });
      const dm = bar.getByRole("button", { name: /^DMs/ });
      const group = bar.getByRole("button", { name: /^Groups/ });
      const official = bar.getByRole("button", { name: /^Official.*3 unread$/ });
      const service = bar.getByRole("button", { name: /^Service.*12 unread$/ });
      // The conversation open beside the list is marked read; the compact window shows only the list, so its 3 stay.
      const total = page.viewportSize().width === viewports.compact.width ? 24 : 21;
      const all = bar.getByRole("button", { name: `All conversations ${total} unread`, exact: true });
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
      await expectScrolledToLatest(page, expect);
      await expectDirectHeaderLayout(page, expect, page.viewportSize().width <= 720 ? 36 : undefined);
    },
  },
  ...["composer-attachments", "composer-attachments-original"].map((name) => ({
    name,
    route: "chat",
    description:
      name === "composer-attachments"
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
      // Wait for the staged video's first frame before checking the Original toggle.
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
      await expectScrolledToLatest(page, expect);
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
      await expectScrolledToLatest(page, expect);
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
      if (page.viewportSize().width === viewports.desktop.width) await expect(row(page, title)).toBeVisible();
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
          ...message,
          type: 49,
          appMessageType: 57,
          body: `Reply ${index + 1}`,
          quote: { type: 1, state: "embedded", serverId: `9900${index}`, embeddedText: `Quoted excerpt ${index + 1}`, ...samples[index] },
        }));
        await route.fulfill({ response, json: data });
      });
    },
    ready: async ({ page, expect }) => {
      const authors = page.locator(".quote-preview > strong");
      await expect(authors).toHaveCount(3);
      for (const author of ["Example Member", "Mei Chen", "You"]) await expect(authors.filter({ hasText: new RegExp(`^${author}$`) })).toHaveCount(1);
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
    actions: async ({ page, expect }) => {
      const viewer = page.getByRole("dialog", { name: "Media viewer" });
      const img = viewer.locator(".photo-viewer-body img.media-preview");
      await expect(img).toBeVisible();
      await expect.poll(() => img.evaluate((el) => el.complete && el.naturalWidth > 0)).toBe(true);
      await assertLightboxCentered(viewer, img, expect);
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
        {
          id: `channels-cover-${index}`,
          accountId: ACCOUNT.id,
          messageId,
          kind: "image",
          variant: "thumbnail",
          actualVariant: "thumbnail",
          state: "available",
          contentType: "image/jpeg",
          byteLength: cover.length,
          sha256: "c".repeat(64),
          filename: "link-preview",
          expiresAt: null,
          reason: null,
          retryable: false,
          jobId: null,
          autoDownloadAllowed: true,
          contentUrl: `/v1/accounts/${ACCOUNT.id}/media/channels-cover-${index}/content`,
          officialWriteback: "unsupported",
        },
        {
          id: `channels-video-${index}`,
          accountId: ACCOUNT.id,
          messageId,
          kind: "video",
          variant: "normal",
          actualVariant: null,
          state: "pending",
          contentType: null,
          byteLength: null,
          sha256: null,
          filename: "channels-video.mp4",
          expiresAt: null,
          reason: null,
          retryable: true,
          jobId: null,
          autoDownloadAllowed: false,
          contentUrl: null,
          officialWriteback: "unsupported",
        },
      ];
      await page.route(/\/threads\/[^/]+\/messages(?:\?.*)?$/, async (route) => {
        const response = await route.fetch();
        if (!response.ok()) return route.fulfill({ response });
        const data = await response.json();
        data.items = data.items.map((message, index) => {
          if (index >= cards.length) return message;
          const card = cards[index];
          ids.set(message.id, index);
          return {
            ...message,
            type: 49,
            appMessageType: 51,
            quote: null,
            body: `[Channels video] ${card.sourceName}: ${card.description}`,
            link: { title: null, url: null, ...card },
          };
        });
        await route.fulfill({ response, json: data });
      });
      await page.route(/\/media\/lookup$/, async (route) => {
        const { messageIds } = route.request().postDataJSON();
        if (!messageIds.some((id) => ids.has(id))) return route.fallback();
        const response = await route.fetch();
        const data = response.ok() ? await response.json() : { items: messageIds.map((messageId) => ({ messageId, assets: [], error: null })) };
        data.items = data.items.map((item) =>
          ids.has(item.messageId) ? { messageId: item.messageId, assets: assets(item.messageId, ids.get(item.messageId)), error: null } : item,
        );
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
  },
  ...contactCardScenes,
  ...channelsScenes,
  ...contactScenes,
  ...groupExtrasScenes,
  ...groupManagementScenes,
  ...foldScenes,
  ...markedUnreadScenes,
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
    description: "Settings dialog on the General tab with display, call preferences and support links.",
    viewports: ["desktop", "narrow"],
    setup: standardWorld,
    target: () => ({ account: ACCOUNT.id }),
    ready: async ({ page, expect }) => {
      await expect(page.getByRole("heading", { name: "Settings" })).toBeVisible();
      await expect(page.getByRole("slider", { name: "Chat font size" })).toBeVisible();
      await expect(page.getByRole("switch", { name: "Camera preview before video calls" })).toBeVisible();
    },
    // The hub address carries the scenes server's port in the rail context.
    mask: (page) => [page.getByText(/^http:\/\/127\.0\.0\.1:\d+$/)],
  },
  {
    name: "chat-font-size-large",
    route: "chat",
    description: "Group conversation rendered at the Largest (20px) chat font size across desktop, narrow and compact viewports.",
    viewports: ["desktop", "narrow", "compact"],
    setup: standardWorld,
    prepare: async ({ page }) => {
      await page.addInitScript(() => {
        localStorage.setItem("agentwechat-chat-font-size", "xxlarge");
      });
    },
    target: (world) => ({ account: ACCOUNT.id, thread: world.group }),
    ready: async ({ page, expect }) => {
      await expect(page.locator("html")).toHaveAttribute("data-chat-font-size", "xxlarge");
      await expect(page.getByText("I can take my car, it fits four")).toBeVisible();
      await expect
        .poll(() =>
          page
            .locator(".messages .bubble")
            .first()
            .evaluate((element) => Number.parseFloat(getComputedStyle(element).fontSize)),
        )
        .toBe(20);
    },
  },
  {
    name: "settings-accounts",
    route: "settings",
    description: "Settings dialog on the Accounts tab with multiple hub accounts and scoped settings.",
    viewports: ["desktop", "narrow"],
    setup: async (sim) => {
      const world = await standardWorld(sim);
      await sim.addAccount(SPARE);
      return world;
    },
    target: () => ({ account: ACCOUNT.id }),
    ready: async ({ page, expect }) => {
      await expect(page.getByRole("heading", { name: "Settings" })).toBeVisible();
    },
    actions: async ({ page, expect }) => {
      await page.getByRole("tab", { name: /^Accounts/ }).click();
      await expect(page.getByText(SPARE.alias)).toBeVisible();
      await expect(page.getByText("Automatic downloads")).toBeVisible();
    },
    // The hub address carries the scenes server's port, and cache totals depend on what was opened.
    mask: (page) => [page.getByText(/^http:\/\/127\.0\.0\.1:\d+$/), page.locator(".cache-usage")],
  },
  {
    name: "settings-hubs",
    route: "settings",
    description: "Settings dialog on the Hubs tab showing the active hub connection and switch controls.",
    viewports: ["desktop", "narrow"],
    setup: standardWorld,
    target: () => ({ account: ACCOUNT.id }),
    ready: async ({ page, expect }) => {
      await expect(page.getByRole("heading", { name: "Settings" })).toBeVisible();
    },
    actions: async ({ page, expect }) => {
      await page.getByRole("tab", { name: /^Hubs/ }).click();
      await expect(page.getByRole("button", { name: "Switch hub" })).toBeVisible();
      await expect(page.getByRole("button", { name: "Connect hub" })).toBeVisible();
    },
    mask: (page) => [page.getByText(/^http:\/\/127\.0\.0\.1:\d+$/)],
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
      await expect(page.getByRole("switch", { name: "Keep this device’s hub running" })).toBeVisible();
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
  ...stickerScenes,
  ...callScenes,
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
    description:
      "Typed read-only message summary cards (payments, contact cards, call records, Mini Program, note, Channels Live, notices, a file still uploading) with localized thread and quote previews.",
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
          summary: {
            kind: "contact_card",
            cardKind: "official_account",
            nickname: "WeChat Team",
            username: "gh_example",
            verified: true,
            certInfo: "Official support updates",
          },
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
          summary: {
            kind: "mini_program",
            appName: "Coffee Express",
            title: "Group order: Iced Oat Latte",
            description: "Tap on your phone to join",
            isProfileCard: false,
          },
        },
        {
          id: "scene-sum-file-upload",
          type: 49,
          appMessageType: 74,
          direction: "incoming",
          senderId: world.mei,
          body: "[File uploading] site-backup.zip",
          summary: { kind: "file_upload", filename: "site-backup.zip", size: 222_927_667 },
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
      await expect(page.locator(".summary-file-upload")).toHaveText(/site-backup\.zip212\.6 MB · Uploading…/);
      const cardAvatarBox = await page
        .locator(".summary-contact-card .summary-contact-avatar")
        .first()
        .evaluate((wrap) => {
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
      await page.route(/\/messages\/scene-card-stranger\/card-avatar(?:\?.*)?$/, (route) => route.fulfill({ body: avatar, contentType: "image/jpeg" }));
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
    description: "Multi-select batch forwarding mode with message checkboxes and a single-row desktop selection bar.",
    viewports: ["desktop", "narrow", "compact"],
    setup: standardWorld,
    target: (world) => ({ account: ACCOUNT.id, thread: world.mei }),
    ready: async ({ page, expect, world }) => {
      const targetMsg = page.locator(`article[data-message-id="${world.booked}"]`);
      await expect(targetMsg).toBeVisible();
      await expect(targetMsg.getByRole("button", { name: "Forward" })).toBeAttached();
    },
    actions: async ({ page, expect, world }) => {
      const targetMsg = page.locator(`article[data-message-id="${world.booked}"]`);
      await targetMsg.scrollIntoViewIfNeeded();
      const more = targetMsg.locator('summary[aria-label="More message actions"]');
      await more.focus();
      await more.click();
      await targetMsg.getByRole("menuitem", { name: "Select messages" }).click();
      const secondRow = page.locator(".message-select-row", {
        hasText: "Are we still on for lunch tomorrow?",
      });
      await secondRow.getByRole("checkbox").click();
      const bar = page.getByRole("region", { name: "Message selection actions" });
      await expect(bar).toBeVisible();
      await expect(bar.getByText("2 messages selected")).toBeVisible();
      await expect(bar.locator(".forward-selection-meta small")).toHaveCount(0);
      await expect(bar.getByRole("button", { name: "Combine and forward" })).toBeEnabled();
      const recallBtn = bar.getByRole("button", { name: "Recall" });
      await expect(recallBtn).toHaveAttribute("aria-disabled", "true");
      await expect(recallBtn).toHaveAccessibleDescription(/Recall is only available for your own recent messages\./);
      await expect(page.getByRole("tooltip")).toHaveCount(0);

      // Verify single-row bar layout on desktop.
      const viewport = page.viewportSize();
      if (viewport && viewport.width >= 1000) {
        const rowMetrics = await bar.evaluate((el) => {
          const meta = el.querySelector(".forward-selection-meta strong");
          const buttons = [...el.querySelectorAll(".forward-selection-actions button")];
          const items = [meta, ...buttons].filter(Boolean).map((node) => {
            const rect = node.getBoundingClientRect();
            return { text: node.textContent?.trim() ?? "", midY: rect.top + rect.height / 2, top: rect.top, bottom: rect.bottom };
          });
          return items;
        });
        expect(rowMetrics.map((item) => item.text)).toEqual([
          "2 messages selected",
          "Forward one by one",
          "Combine and forward",
          "Download",
          "Recall",
          "Cancel",
        ]);
        const minMidY = Math.min(...rowMetrics.map((item) => item.midY));
        const maxMidY = Math.max(...rowMetrics.map((item) => item.midY));
        expect(maxMidY - minMidY, "selection bar stays on one row on desktop").toBeLessThanOrEqual(4);
      }
    },
  },
  ...downloadScenes,
  ...fileUploadScenes,
  ...chatHistoryScenes,
  ...appMessageScenes,
  ...articleScenes,
  ...momentsScenes,
  ...officialAccountsScenes,
  ...omniSearchScenes,
  ...patScenes,
  ...contactDetailsScenes,
  ...favoritesScenes,
  ...redPacketScenes,
  ...mediaGroupScenes,
  ...mediaReplyScenes,
  ...locationScenes,
  ...locationAndMiniProgramScenes,
  ...messageReadingScenes,
  ...remindersAndRecallScenes,
  ...partialQuoteScenes,
  ...meScenes,
  ...accessKeysScenes,
  ...historySearchScenes,
  ...inlineLinkScenes,
  ...sendRetryScenes,
  ...clawbotScenes,
];
