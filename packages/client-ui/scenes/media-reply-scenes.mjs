import { readFile } from "node:fs/promises";
import { WECHAT_MESSAGE_TYPE } from "@agent-wechat/shared";
import { ACCOUNT } from "./accounts.mjs";
import { standardWorld } from "./shared.mjs";

const FIXTURE_FILES = {
  "afternoon-walk.jpg": { mimeType: "image/jpeg", path: "../../../docs/demo/gallery/fixtures/media/afternoon-walk.jpg" },
  "launch-notes.txt": { mimeType: "text/plain", path: "../../../docs/demo/gallery/fixtures/media/launch-notes.txt" },
};

async function stageFiles(page, names) {
  await page.getByLabel("Choose attachment").setInputFiles(
    await Promise.all(
      names.map(async (name) => {
        const spec = FIXTURE_FILES[name];
        return {
          name,
          mimeType: spec.mimeType,
          buffer: await readFile(new URL(spec.path, import.meta.url)),
        };
      }),
    ),
  );
}

async function waitUntil(what, read, done, timeoutMs = 30_000) {
  const deadline = Date.now() + timeoutMs;
  for (;;) {
    const value = await read();
    if (done(value)) return value;
    if (Date.now() > deadline) throw new Error(`Timed out waiting for ${what}`);
    await new Promise((resolve) => setTimeout(resolve, 50));
  }
}

async function seedIncomingMediaReplies(sim) {
  const world = await standardWorld(sim);
  const initial = await sim.messages(world.mei);
  const ownMsg = initial.find((m) => m.body === "Yes, noon works. Where should we meet?");
  const lunchMsg = initial.find((m) => m.body === "Are we still on for lunch tomorrow?");
  await sim.advance(20);
  await sim.media(world.mei, "image", { replyTo: ownMsg.serverId });
  await sim.advance(20);
  await sim.media(world.mei, "sticker", { replyTo: lunchMsg.serverId });
  await sim.settled(world.mei, initial.length + 2);
  const messages = await sim.messages(world.mei);
  const replies = messages.filter((m) => m.quote);
  await sim.warmPhotos(world.mei);
  await sim.autoDownloaded(replies.map((m) => m.id));
  return {
    ...world,
    ownMsgId: ownMsg.id,
    photoReplyId: replies.find((m) => m.type === WECHAT_MESSAGE_TYPE.IMAGE).id,
    stickerReplyId: replies.find((m) => m.type === WECHAT_MESSAGE_TYPE.STICKER).id,
  };
}

function incomingMediaRepliesWorld(sim) {
  return sim.snapshot("media-replies-incoming", seedIncomingMediaReplies);
}

async function seedOutgoingMediaReplies(sim) {
  const world = await standardWorld(sim);
  const initial = await sim.messages(world.mei);
  const bookedMsg = initial.find((m) => m.id === world.booked);
  const lunchMsg = initial.find((m) => m.body === "Are we still on for lunch tomorrow?");
  await sim.advance(20);
  await sim.media(world.mei, "image", { self: true, replyTo: bookedMsg.serverId });
  await sim.advance(20);
  await sim.media(world.mei, "sticker", { self: true, replyTo: lunchMsg.serverId });
  await sim.settled(world.mei, initial.length + 2);
  const messages = await sim.messages(world.mei);
  const replies = messages.filter((m) => m.quote);
  await sim.warmPhotos(world.mei);
  await sim.autoDownloaded(replies.map((m) => m.id));
  return {
    ...world,
    photoReplyId: replies.find((m) => m.type === WECHAT_MESSAGE_TYPE.IMAGE).id,
    stickerReplyId: replies.find((m) => m.type === WECHAT_MESSAGE_TYPE.STICKER).id,
  };
}

function outgoingMediaRepliesWorld(sim) {
  return sim.snapshot("media-replies-outgoing", seedOutgoingMediaReplies);
}

async function seedVideoMediaReplies(sim) {
  const world = await standardWorld(sim);
  const initial = await sim.messages(world.mei);
  const ownMsg = initial.find((m) => m.body === "Yes, noon works. Where should we meet?");
  const bookedMsg = initial.find((m) => m.id === world.booked);
  await sim.advance(20);
  await sim.media(world.mei, "video", { replyTo: ownMsg.serverId });
  await sim.advance(20);
  await sim.media(world.mei, "video", { self: true, replyTo: bookedMsg.serverId });
  await sim.settled(world.mei, initial.length + 2);
  const messages = await sim.messages(world.mei);
  const videos = messages.filter((m) => m.type === WECHAT_MESSAGE_TYPE.VIDEO && m.quote);
  await sim.warmPhotos(world.mei);
  await sim.autoDownloaded(videos.map((m) => m.id));
  return {
    ...world,
    incomingVideoId: videos.find((m) => m.direction === "incoming").id,
    outgoingVideoId: videos.find((m) => m.direction === "outgoing").id,
  };
}

function videoMediaRepliesWorld(sim) {
  return sim.snapshot("media-replies-video", seedVideoMediaReplies);
}

async function seedRecalledAndVoiceMediaReply(sim) {
  const world = await standardWorld(sim);
  const initial = await sim.messages(world.mei);
  const bookedMsg = initial.find((m) => m.id === world.booked);
  await sim.advance(20);
  await sim.inbound(world.mei, "Let's meet by the north exit instead");
  await sim.settled(world.mei, initial.length + 1);
  const withTarget = await sim.messages(world.mei);
  const recallTarget = withTarget.find((m) => m.body === "Let's meet by the north exit instead");
  await sim.advance(20);
  await sim.media(world.mei, "image", { replyTo: recallTarget.serverId });
  await sim.advance(20);
  await sim.media(world.mei, "voice", { replyTo: bookedMsg.serverId });
  await sim.settled(world.mei, withTarget.length + 2);
  await sim.advance(15);
  await sim.recallMessage(world.mei, recallTarget.serverId, { replacementText: "Mei recalled a message" });
  const after = await waitUntil(
    "recalled media reply to project",
    () => sim.messages(world.mei),
    (items) => items.some((m) => m.type === WECHAT_MESSAGE_TYPE.IMAGE && m.quote?.state === "recalled"),
  );
  const mediaReplies = after.filter((m) => m.quote);
  await sim.warmPhotos(world.mei);
  await sim.autoDownloaded(mediaReplies.map((m) => m.id));
  return {
    ...world,
    recalledPhotoReplyId: mediaReplies.find((m) => m.type === WECHAT_MESSAGE_TYPE.IMAGE).id,
    voiceReplyId: mediaReplies.find((m) => m.type === WECHAT_MESSAGE_TYPE.VOICE).id,
  };
}

function recalledAndVoiceMediaReplyWorld(sim) {
  return sim.snapshot("media-reply-recalled", seedRecalledAndVoiceMediaReply);
}

async function seedCollageMediaReply(sim) {
  const world = await standardWorld(sim);
  const initial = await sim.messages(world.mei);
  const bookedMsg = initial.find((m) => m.id === world.booked);
  await sim.advance(20);
  await sim.mediaGroup(world.mei, ["image", "image", "image"], {
    self: true,
    groupId: "reply-collage-set",
    replyTo: bookedMsg.serverId,
  });
  await sim.settled(world.mei, initial.length + 3);
  const messages = await sim.messages(world.mei);
  const grouped = messages.filter((m) => m.mediaGroup?.id === "reply-collage-set");
  await sim.warmPhotos(world.mei);
  await sim.autoDownloaded(grouped.map((m) => m.id));
  return {
    ...world,
    collageAnchorId: grouped.find((m) => m.quote).id,
  };
}

function collageMediaReplyWorld(sim) {
  return sim.snapshot("media-reply-collage", seedCollageMediaReply);
}

export const mediaReplyScenes = [
  {
    name: "media-replies-incoming",
    route: "chat",
    description: "Incoming photo and sticker replies showing compact quote previews above the media.",
    viewports: ["desktop", "narrow"],
    setup: incomingMediaRepliesWorld,
    target: (world) => ({ account: ACCOUNT.id, thread: world.mei }),
    ready: async ({ page, expect, world }) => {
      const photo = page.locator(`article[data-message-id="${world.photoReplyId}"]`);
      const sticker = page.locator(`article[data-message-id="${world.stickerReplyId}"]`);
      await expect(photo.locator(".media-reply > .quote-preview")).toContainText("Yes, noon works");
      await expect(photo.locator(".media-reply > .quote-preview")).toBeInViewport();
      await expect(sticker.locator(".media-reply > .quote-preview")).toContainText("Are we still on for lunch tomorrow?");
      await expect(sticker.locator(".sticker-card img")).toBeVisible();
    },
  },
  {
    name: "media-replies-outgoing",
    route: "chat",
    description: "Outgoing photo and sticker replies right-aligned with compact quote previews above the media.",
    viewports: ["desktop", "narrow"],
    setup: outgoingMediaRepliesWorld,
    target: (world) => ({ account: ACCOUNT.id, thread: world.mei }),
    ready: async ({ page, expect, world }) => {
      const photo = page.locator(`article.own[data-message-id="${world.photoReplyId}"]`);
      const sticker = page.locator(`article.own[data-message-id="${world.stickerReplyId}"]`);
      await expect(photo.locator(".media-reply > .quote-preview")).toContainText("I booked the place near the station");
      await expect(photo.locator(".media-reply > .quote-preview")).toBeInViewport();
      await expect(sticker.locator(".media-reply > .quote-preview")).toContainText("Are we still on for lunch tomorrow?");
      await expect(sticker.locator(".sticker-card img")).toBeVisible();
    },
  },
  {
    name: "media-replies-video",
    route: "chat",
    description: "Incoming and outgoing video replies with compact quote previews above the video cards.",
    viewports: ["desktop", "narrow"],
    setup: videoMediaRepliesWorld,
    target: (world) => ({ account: ACCOUNT.id, thread: world.mei }),
    ready: async ({ page, expect, world }) => {
      const incoming = page.locator(`article[data-message-id="${world.incomingVideoId}"]`);
      const outgoing = page.locator(`article.own[data-message-id="${world.outgoingVideoId}"]`);
      await expect(incoming.locator(".media-reply > .quote-preview")).toContainText("Yes, noon works");
      await expect(incoming.locator(".media-reply > .quote-preview")).toBeInViewport();
      await expect(outgoing.locator(".media-reply > .quote-preview")).toContainText("I booked the place near the station");
      await expect(outgoing.locator(".media-reply > .quote-preview")).toBeInViewport();
    },
  },
  {
    name: "media-reply-recalled",
    route: "chat",
    description: "Photo reply whose quoted original was recalled alongside an incoming voice note reply.",
    viewports: ["desktop", "narrow"],
    setup: recalledAndVoiceMediaReplyWorld,
    target: (world) => ({ account: ACCOUNT.id, thread: world.mei }),
    ready: async ({ page, expect, world }) => {
      const recalledPhoto = page.locator(`article[data-message-id="${world.recalledPhotoReplyId}"]`);
      const voice = page.locator(`article[data-message-id="${world.voiceReplyId}"]`);
      await expect(recalledPhoto.locator(".media-reply > .quote-preview")).toContainText("Message recalled");
      await expect(voice.locator(".media-reply > .quote-preview")).toContainText("I booked the place near the station");
      await expect(voice.locator("audio.media-audio")).toBeVisible();
    },
  },
  {
    name: "media-reply-collage",
    route: "chat",
    description: "Outgoing three-photo media-set collage reply with a compact quote preview above the grid.",
    viewports: ["desktop", "narrow"],
    setup: collageMediaReplyWorld,
    target: (world) => ({ account: ACCOUNT.id, thread: world.mei }),
    ready: async ({ page, expect, world }) => {
      const collage = page.locator(`article.own[data-message-id="${world.collageAnchorId}"]`);
      await expect(collage.locator(".media-reply > .quote-preview")).toContainText("I booked the place near the station");
      await expect(collage.locator(".media-reply > .quote-preview")).toBeInViewport();
      await expect(collage.locator(".media-collage-grid.layout-3 .media-collage-tile")).toHaveCount(3);
    },
  },
  {
    name: "composer-media-reply",
    route: "chat",
    description: "Composer replying to a message with a staged photo attachment and no text with Send enabled.",
    viewports: ["desktop", "narrow", "compact"],
    setup: standardWorld,
    target: (world) => ({ account: ACCOUNT.id, thread: world.mei }),
    ready: async ({ page, expect, world }) => {
      await expect(page.locator(`article[data-message-id="${world.booked}"]`)).toBeVisible();
      await expect(page.getByRole("button", { name: "Attach file" })).toBeEnabled();
    },
    actions: async ({ page, expect, world }) => {
      const targetMsg = page.locator(`article[data-message-id="${world.booked}"]`);
      await targetMsg.hover();
      await targetMsg.getByRole("button", { name: "Reply" }).click();
      await expect(page.getByRole("region", { name: "Replying to message" })).toContainText("I booked the place near the station");
      await stageFiles(page, ["afternoon-walk.jpg"]);
      await expect(page.getByRole("region", { name: "Staged attachments" })).toContainText("1 attachment");
      await expect(page.locator(".composer > .field-help")).toHaveCount(0);
      await expect(page.locator("button.send-btn")).toBeEnabled();
    },
  },
  {
    name: "media-reply-pending",
    route: "chat",
    description: "Pending outgoing photo reply showing the compact pending quote preview, progress ring, and cancel action.",
    viewports: ["desktop", "narrow"],
    setup: standardWorld,
    target: (world) => ({ account: ACCOUNT.id, thread: world.mei }),
    ready: async ({ page, expect, world }) => {
      await expect(page.locator(`article[data-message-id="${world.booked}"]`)).toBeVisible();
      await expect(page.getByRole("button", { name: "Attach file" })).toBeEnabled();
    },
    actions: async ({ page, expect, world }) => {
      const pendingJob = {
        id: "0",
        accountId: ACCOUNT.id,
        kind: "send",
        state: "running",
        phase: "uploading",
        attempts: 1,
        cancelRequested: false,
        retryable: false,
        reason: null,
        assetId: null,
        sourceId: null,
        threadId: world.mei,
        serverMessageId: null,
        completedBytes: 65,
        totalBytes: 100,
        result: {},
        createdAt: "1700000900",
        updatedAt: "1700000900",
      };
      let capturedQuote = null;
      await page.route(/\/v1\/accounts\/[^/]+\/sends$/, (route) => {
        if (route.request().method() !== "POST") return route.continue();
        capturedQuote = route.request().postDataJSON().quote ?? null;
        return route.fulfill({ status: 202, json: pendingJob });
      });
      await page.route(/\/v1\/accounts\/[^/]+\/media-jobs\/0$/, (route) => route.fulfill({ json: pendingJob }));

      const targetMsg = page.locator(`article[data-message-id="${world.booked}"]`);
      await targetMsg.hover();
      await targetMsg.getByRole("button", { name: "Reply" }).click();
      await stageFiles(page, ["afternoon-walk.jpg"]);
      await page.locator("button.send-btn").click();
      await expect(page.getByRole("region", { name: "Replying to message" })).toHaveCount(0);
      await expect(page.locator(".message.own .media-reply > .pending-quote")).toContainText("I booked the place near the station");
      await expect(page.locator(".message.own").getByRole("button", { name: "Cancel" })).toHaveCount(1);
      await expect(page.getByRole("progressbar", { name: "Sending" })).toHaveAttribute("aria-valuenow", "65");
      expect(capturedQuote?.messageId).toBe(world.booked);
    },
  },
  {
    name: "media-reply-interactions",
    coveredBy: "composer-media-reply",
    route: "chat",
    description: "Verifies quote jump on media replies, file reply text requirement, photo reply send with pending preview, and sticker reply submission.",
    viewports: ["desktop"],
    setup: incomingMediaRepliesWorld,
    target: (world) => ({ account: ACCOUNT.id, thread: world.mei }),
    prepare: async ({ page }) => {
      const gif = await readFile(new URL("../../native-client-rust/crates/wechat-simulator/fixtures/sticker.gif", import.meta.url));
      const stickerId = "1".padStart(32, "0");
      const stickerAsset = {
        id: `sticker-${stickerId}`,
        accountId: ACCOUNT.id,
        messageId: null,
        kind: "sticker",
        variant: "original",
        actualVariant: "original",
        state: "available",
        contentType: "image/gif",
        byteLength: gif.length,
        sha256: "a".repeat(64),
        filename: `${stickerId}.gif`,
        retryable: false,
        contentUrl: `/v1/accounts/${ACCOUNT.id}/media/sticker-${stickerId}/content`,
        officialWriteback: "complete",
      };
      await page.route(/\/capabilities$/, async (route) => {
        const response = await route.fetch();
        await route.fulfill({ response, json: { ...(await response.json()), stickers: true } });
      });
      await page.route(/\/custom-stickers(?:\?.*)?$/, (route) =>
        route.fulfill({ json: { items: [{ id: stickerId, caption: "Wave", original: stickerAsset }], revision: "b".repeat(64), freshness: "profile" } }),
      );
      await page.route(/\/sticker-packs(?:\?.*)?$/, (route) => route.fulfill({ json: { items: [], nextCursor: null, coverage: "account_added" } }));
      await page.route(/\/media\/sticker-[^/]+\/content(?:\?.*)?$/, (route) => route.fulfill({ body: gif, contentType: "image/gif" }));
      await page.route(/\/media-jobs\/scene-sticker-reply$/, (route) =>
        route.fulfill({ json: { id: "scene-sticker-reply", kind: "sticker_send", state: "accepted" } }),
      );
    },
    ready: async ({ page, expect, world }) => {
      await expect(page.locator(`article[data-message-id="${world.photoReplyId}"] .media-reply > .quote-preview`)).toBeVisible();
      await expect(page.getByRole("button", { name: "Stickers", exact: true })).toBeEnabled();
    },
    actions: async ({ page, expect, world }) => {
      // 1. Clicking a media reply's quote preview jumps to and highlights the original message.
      const incomingPhoto = page.locator(`article[data-message-id="${world.photoReplyId}"]`);
      await incomingPhoto.locator(".media-reply > .quote-preview").click();
      await expect(page.locator(`article.quote-target[data-message-id="${world.ownMsgId}"]`)).toBeVisible();

      // 2. Replying with a non-media file and no text stays disabled and shows help text.
      const booked = page.locator(`article[data-message-id="${world.booked}"]`);
      await booked.scrollIntoViewIfNeeded();
      await booked.hover();
      await booked.getByRole("button", { name: "Reply" }).click();
      await stageFiles(page, ["launch-notes.txt"]);
      await expect(page.locator(".composer > .field-help")).toContainText("Files");
      await expect(page.locator("button.send-btn")).toBeDisabled();
      await page.getByRole("button", { name: "Remove launch-notes.txt" }).click();

      // 3. Replying with a photo and no text sends `quote`, shows pending preview, clears reply, and commits.
      let releaseSend;
      const sendGate = new Promise((resolve) => {
        releaseSend = resolve;
      });
      const sentBodies = [];
      await page.route(/\/v1\/accounts\/[^/]+\/sends$/, async (route) => {
        if (route.request().method() !== "POST") return route.continue();
        const body = route.request().postDataJSON();
        sentBodies.push(body);
        if (body.kind === "image") {
          await sendGate;
          return route.continue();
        }
        if (body.kind === "sticker") {
          return route.fulfill({ status: 202, json: { id: "scene-sticker-reply", kind: "sticker_send", state: "accepted" } });
        }
        return route.continue();
      });

      await stageFiles(page, ["afternoon-walk.jpg"]);
      await expect(page.locator("button.send-btn")).toBeEnabled();
      await page.locator("button.send-btn").click();
      // Reply is consumed immediately on Send while the pending media card carries the quote preview.
      await expect(page.getByRole("region", { name: "Replying to message" })).toHaveCount(0);
      await expect(page.locator(".media-reply > .pending-quote")).toContainText("I booked the place near the station");
      // Sending text while the photo reply is still in flight must not repeat the quote.
      await page.getByRole("textbox", { name: "Message" }).fill("Plain text while photo uploads");
      await page.locator("button.send-btn").click();
      await expect.poll(() => sentBodies.some((item) => item.text === "Plain text while photo uploads")).toBe(true);
      expect(sentBodies.find((item) => item.text === "Plain text while photo uploads")?.quote).toBeUndefined();
      releaseSend();
      await expect.poll(() => sentBodies.filter((item) => item.kind === "image").length).toBe(1);
      expect(sentBodies.find((item) => item.kind === "image")?.quote?.messageId).toBe(world.booked);
      await expect(page.locator(".message.own .media-reply > .quote-preview")).toContainText("I booked the place near the station");

      // 4. Replying with a Saved sticker sends `kind: "sticker"` with `quote` and clears the reply.
      await booked.scrollIntoViewIfNeeded();
      await booked.hover();
      await booked.getByRole("button", { name: "Reply" }).click();
      await page.getByRole("button", { name: "Stickers", exact: true }).click();
      await expect(page.locator(".sticker-tile img").first()).toBeVisible();
      await page.locator(".sticker-tile").first().click();
      await expect(page.locator(".sticker-draft")).toHaveCount(1);
      await expect(page.locator("button.send-btn")).toBeEnabled();
      await page.locator("button.send-btn").click();
      await expect.poll(() => sentBodies.filter((item) => item.kind === "sticker").length).toBe(1);
      expect(sentBodies.find((item) => item.kind === "sticker")?.quote?.messageId).toBe(world.booked);
      await expect(page.getByRole("region", { name: "Replying to message" })).toHaveCount(0);
    },
  },
];
