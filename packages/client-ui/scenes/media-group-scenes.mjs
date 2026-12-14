import { readFile } from "node:fs/promises";
import { ACCOUNT } from "./accounts.mjs";
import { assertLightboxCentered, standardWorld } from "./shared.mjs";

const FIXTURE_FILES = {
  "afternoon-walk.jpg": { mimeType: "image/jpeg", path: "../../../docs/demo/gallery/fixtures/media/afternoon-walk.jpg" },
  "afternoon-walk-compressed.jpg": { mimeType: "image/jpeg", path: "../../../docs/demo/gallery/fixtures/media/afternoon-walk-compressed.jpg" },
  "afternoon-walk.mp4": { mimeType: "video/mp4", path: "../../../docs/demo/gallery/fixtures/media/afternoon-walk.mp4" },
  "channels-cover.jpg": { mimeType: "image/jpeg", path: "./fixtures/channels-cover.jpg" },
  "launch-notes.txt": { mimeType: "text/plain", path: "../../../docs/demo/gallery/fixtures/media/launch-notes.txt" },
};

async function stageFiles(page, names) {
  await page.locator("input.attachment-input").setInputFiles(
    await Promise.all(
      names.map(async (name, index) => {
        const spec = FIXTURE_FILES[name];
        const dot = name.lastIndexOf(".");
        const uniqueName = dot > 0 ? `${name.slice(0, dot)}-${index + 1}${name.slice(dot)}` : `${name}-${index + 1}`;
        return {
          name: uniqueName,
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

async function seedMediaSetWorld(sim) {
  const world = await standardWorld(sim);
  await sim.advance(30);
  const three = await sim.mediaGroup(world.mei, [
    { kind: "image", art: "sunset" },
    { kind: "image", art: "forest" },
    { kind: "image", art: "coffee" },
  ]);
  await sim.advance(25);
  await sim.inbound(world.mei, "And here are a few more from the hike");
  await sim.advance(20);
  const five = await sim.mediaGroup(world.mei, [
    { kind: "image", art: "harbor" },
    { kind: "video", art: "forest" },
    { kind: "image", art: "autumn" },
    { kind: "image", art: "editorial" },
    { kind: "video", art: "bench" },
  ]);
  await sim.settled(world.mei, 14);
  const messages = await sim.messages(world.mei);
  const groupMessages = messages.filter((item) => item.mediaGroup && !item.recall);
  await sim.autoDownloaded(groupMessages.map((item) => item.id));
  const fiveMessages = messages.filter((item) => item.mediaGroup?.id === five.group_id && !item.recall);
  return {
    ...world,
    threeGroupId: three.group_id,
    fiveGroupId: five.group_id,
    secondMixedId: fiveMessages[1]?.id,
  };
}

function mediaSetWorld(sim) {
  return sim.snapshot("media-set", seedMediaSetWorld);
}

async function seedOverflowAndRecalledWorld(sim) {
  const world = await standardWorld(sim);
  await sim.advance(30);
  const partial = await sim.mediaGroup(world.mei, [
    { kind: "image", art: "coffee" },
    { kind: "image", art: "bench" },
    { kind: "image", art: "harbor" },
  ]);
  await sim.settled(world.mei, 8);
  await sim.advance(15);
  await sim.recallMessage(world.mei, partial.server_ids[1], { replacementText: "Mei recalled a message" });
  await waitUntil(
    "the group member recall to project",
    () => sim.messages(world.mei),
    (items) => items.some((item) => item.serverId === partial.server_ids[1] && Boolean(item.recall)),
  );
  await sim.advance(45);
  const twelve = await sim.mediaGroup(world.mei, [
    { kind: "image", art: "sunset" },
    { kind: "image", art: "forest" },
    { kind: "video", art: "harbor" },
    { kind: "image", art: "coffee" },
    { kind: "image", art: "bench" },
    { kind: "image", art: "editorial" },
    { kind: "image", art: "autumn" },
    { kind: "image", art: "live" },
    { kind: "image", art: "sunset" },
    { kind: "image", art: "forest" },
    { kind: "image", art: "coffee" },
    { kind: "image", art: "harbor" },
  ]);
  await sim.settled(world.mei, 20);
  const messages = await sim.messages(world.mei);
  const partialVisible = messages.filter((item) => item.mediaGroup?.id === partial.group_id && !item.recall);
  const twelveVisible = messages.filter((item) => item.mediaGroup?.id === twelve.group_id && !item.recall).slice(0, 9);
  await sim.autoDownloaded([...partialVisible, ...twelveVisible].map((item) => item.id));
  return {
    ...world,
    partialGroupId: partial.group_id,
    twelveGroupId: twelve.group_id,
  };
}

function overflowAndRecalledWorld(sim) {
  return sim.snapshot("media-set-overflow", seedOverflowAndRecalledWorld);
}

export const mediaGroupScenes = [
  {
    name: "chat-media-set",
    route: "chat",
    description: "Received 3-photo set and 5-item mixed photo and video set rendered as borderless adaptive collages in chat.",
    viewports: ["desktop", "narrow", "compact"],
    setup: mediaSetWorld,
    target: (world) => ({ account: ACCOUNT.id, thread: world.mei }),
    ready: async ({ page, expect }) => {
      await expect(page.locator(".media-collage-grid.layout-3")).toBeVisible();
      await expect(page.locator(".media-collage-grid.layout-5")).toBeVisible();
      await expect(page.locator(".media-collage-grid.layout-5 .ui-play-badge")).toHaveCount(2);
    },
  },
  {
    name: "chat-media-set-navigation",
    coveredBy: "chat-media-set",
    route: "chat",
    description: "Clicking a collage tile opens the flat carousel at that item and Show message jumps back and highlights the collage.",
    viewports: ["desktop"],
    setup: mediaSetWorld,
    target: (world) => ({ account: ACCOUNT.id, thread: world.mei }),
    ready: async ({ page, expect }) => {
      await expect(page.locator(".media-collage-grid.layout-5")).toBeVisible();
    },
    actions: async ({ page, expect, world }) => {
      const tile = page.locator(`.media-collage-tile[data-message-id="${world.secondMixedId}"]`);
      await expect(tile).toBeVisible();
      await tile.click();
      const lightbox = page.locator("dialog.photo-viewer[open]");
      await expect(lightbox).toBeVisible();
      await expect(lightbox.getByRole("button", { name: "Show message" })).toBeVisible();
      const stageMedia = lightbox.locator(".photo-viewer-body video, .photo-viewer-body img.media-preview").first();
      await expect(stageMedia).toBeVisible();
      await assertLightboxCentered(lightbox, stageMedia, expect);
      await lightbox.getByRole("button", { name: "Show message" }).click();
      await expect(lightbox).toHaveCount(0);
      await expect(page.locator(".media-collage-message.quote-target")).toHaveCount(1);
      await expect(page.locator(`.media-collage-tile.is-target-tile[data-message-id="${world.secondMixedId}"]`)).toBeVisible();
    },
  },
  {
    name: "chat-media-set-overflow",
    route: "chat",
    description: "A 12-item media set rendered as a 3x3 collage with a +3 scrim above a recalled-member partial 2-up collage and recall notice.",
    viewports: ["desktop", "narrow"],
    setup: overflowAndRecalledWorld,
    target: (world) => ({ account: ACCOUNT.id, thread: world.mei }),
    ready: async ({ page, expect }) => {
      await expect(page.locator(".media-collage-grid.layout-2")).toBeVisible();
      await expect(page.getByText("Mei recalled a message")).toBeVisible();
      await expect(page.locator(".media-collage-grid.layout-9")).toBeVisible();
      await expect(page.locator(".media-collage-more")).toHaveText("+3");
    },
  },
  {
    name: "composer-attachments-set",
    route: "chat",
    description: "Three staged photos and videos in the attachment tray with Send as a set checked and its help tooltip open.",
    viewports: ["desktop", "narrow", "compact"],
    setup: standardWorld,
    target: (world) => ({ account: ACCOUNT.id, thread: world.mei }),
    ready: async ({ page, expect }) => {
      await expect(page.getByText("I booked the place near the station")).toBeVisible();
    },
    actions: async ({ page, expect }) => {
      await expect(page.getByRole("button", { name: "Attach file" })).toBeEnabled();
      await stageFiles(page, ["afternoon-walk.jpg", "afternoon-walk.mp4", "channels-cover.jpg"]);
      const tray = page.getByRole("region", { name: "Staged attachments" });
      await expect(tray.getByText("3 attachments")).toBeVisible();
      await expect.poll(() => tray.locator("video").evaluate((video) => video.readyState)).toBeGreaterThanOrEqual(2);
      const sendAsSet = tray.getByRole("checkbox", { name: "Send as a set" });
      await expect(sendAsSet).toBeEnabled();
      await expect(sendAsSet).not.toBeChecked();
      await sendAsSet.check();
      await expect(sendAsSet).toBeChecked();
      await tray.getByRole("button", { name: "About sending as a set" }).focus();
      await expect(page.getByRole("tooltip")).toContainText("3 or more photos and videos");
    },
  },
  {
    name: "composer-attachments-set-mixed",
    coveredBy: "composer-attachments-set",
    route: "chat",
    description: "Adding a non-media file disables Send as a set while keeping the option visible with an explanation.",
    viewports: ["desktop"],
    setup: standardWorld,
    target: (world) => ({ account: ACCOUNT.id, thread: world.mei }),
    ready: async ({ page, expect }) => {
      await expect(page.getByText("I booked the place near the station")).toBeVisible();
    },
    actions: async ({ page, expect }) => {
      await expect(page.getByRole("button", { name: "Attach file" })).toBeEnabled();
      await stageFiles(page, ["afternoon-walk.jpg", "afternoon-walk.mp4", "channels-cover.jpg", "launch-notes.txt"]);
      const tray = page.getByRole("region", { name: "Staged attachments" });
      await expect(tray.getByText("4 attachments")).toBeVisible();
      const sendAsSet = tray.getByRole("checkbox", { name: "Send as a set" });
      await expect(sendAsSet).toBeDisabled();
      await expect(sendAsSet).not.toBeChecked();
      await tray.getByRole("button", { name: "About sending as a set" }).focus();
      await expect(page.getByRole("tooltip")).toContainText("Remove non-photo/video files");
    },
  },
  {
    name: "sending-media-set-partial",
    route: "chat",
    description: "An outgoing 5-item media set in partial-failure state showing failed tile pills, sent and failed counts, and Retry unsent.",
    viewports: ["desktop", "narrow"],
    setup: standardWorld,
    target: (world) => ({ account: ACCOUNT.id, thread: world.mei }),
    ready: async ({ page, expect }) => {
      await expect(page.getByText("I booked the place near the station")).toBeVisible();
    },
    actions: async ({ page, expect }) => {
      await expect(page.getByRole("button", { name: "Attach file" })).toBeEnabled();
      const partialJob = (items) => ({
        id: "batch-partial",
        accountId: ACCOUNT.id,
        kind: "send_batch",
        state: "partial",
        phase: "completed",
        attempts: 1,
        cancelRequested: false,
        retryable: true,
        reason: "upstream_failed",
        assetId: null,
        sourceId: null,
        threadId: "sim_mei",
        serverMessageId: null,
        completedBytes: 300,
        totalBytes: 500,
        createdAt: "1700000900",
        updatedAt: "1700000901",
        result: {
          messageIds: [],
          mediaGroup: { id: "g-partial", count: items.length },
          items: items.map((item, index) => ({
            index,
            kind: item.kind,
            sourceId: item.sourceId,
            jobId: `child-${index}`,
            state: index < 3 ? "accepted" : "failed",
            serverMessageId: index < 3 ? `90001${index}` : null,
            messageId: null,
            reason: index < 3 ? null : "upstream_failed",
            retryable: index >= 3,
          })),
        },
      });
      let savedJob = null;
      await page.route(/\/v1\/accounts\/[^/]+\/sends$/, (route) => {
        if (route.request().method() !== "POST") return route.continue();
        const body = route.request().postDataJSON();
        if (body.kind !== "media_batch") return route.continue();
        savedJob = partialJob(body.items);
        return route.fulfill({ status: 202, json: savedJob });
      });
      await page.route(/\/v1\/accounts\/[^/]+\/media-jobs\/batch-partial$/, (route) => route.fulfill({ json: savedJob ?? partialJob([]) }));

      await stageFiles(page, ["afternoon-walk.jpg", "afternoon-walk.mp4", "channels-cover.jpg", "afternoon-walk-compressed.jpg", "afternoon-walk.jpg"]);
      const tray = page.getByRole("region", { name: "Staged attachments" });
      await expect(tray.getByText("5 attachments")).toBeVisible();
      await tray.getByRole("checkbox", { name: "Send as a set" }).check();
      await page.locator("button.send-btn").click();

      const pending = page.locator('[data-media-batch="true"][data-media-state="partial"]');
      await expect(pending).toBeVisible();
      await expect(pending.locator(".media-collage-grid.layout-5")).toBeVisible();
      await expect(pending.getByText("3 sent · 2 failed")).toBeVisible();
      await expect(pending.getByRole("button", { name: "Retry unsent" })).toBeVisible();
      await expect(pending.locator(".media-collage-status-pill")).toHaveCount(2);
    },
  },
];
