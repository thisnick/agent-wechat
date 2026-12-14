// Walkthrough of staging 3+ media items with "Send as a set", sending as a collage, and viewing an item in the carousel.
import { readFile } from "node:fs/promises";
import { ACCOUNT } from "../scenes/accounts.mjs";
import { standardWorld } from "../scenes/scenes.mjs";

const FIXTURES = [
  { name: "trail-ridge.jpg", mimeType: "image/jpeg", path: "../../../docs/demo/gallery/fixtures/media/afternoon-walk.jpg" },
  { name: "creek-clip.mp4", mimeType: "video/mp4", path: "../../../docs/demo/gallery/fixtures/media/afternoon-walk.mp4" },
  { name: "harbor-dusk.jpg", mimeType: "image/jpeg", path: "../scenes/fixtures/channels-cover.jpg" },
];

export default {
  description: "Staging three photos and videos with Send as a set, sending them as a borderless collage in chat, and opening one in the carousel.",
  viewport: "desktop",
  setup: async (sim) => {
    const world = await standardWorld(sim);
    await sim.advance(30);
    await sim.mediaGroup(world.mei, [
      { kind: "image", art: "sunset" },
      { kind: "video", art: "forest" },
      { kind: "image", art: "coffee" },
      { kind: "image", art: "harbor" },
      { kind: "image", art: "autumn" },
    ]);
    await sim.settled(world.mei, 10);
    const messages = await sim.messages(world.mei);
    await sim.autoDownloaded(messages.filter((item) => item.mediaGroup && !item.recall).map((item) => item.id));
    return world;
  },
  route: "chat",
  target: (world) => ({ account: ACCOUNT.id, thread: world.mei }),
  ready: async ({ page, expect }) => {
    await expect(page.locator(".media-collage-grid.layout-5")).toBeVisible();
  },
  run: async ({ page, expect, video }) => {
    await video.chapter("Received media set", "Grouped photos and videos render as a borderless adaptive collage");
    await video.caption("Five incoming items from Mei render together as one 2+3 collage");
    await video.pause(1500);
    await video.caption(null);

    await video.chapter("Send as a set", "Stage three photos and videos in the attachment tray");
    await video.caption("Stage 2 photos and 1 video — Send as a set appears beside Original media quality");
    const files = await Promise.all(
      FIXTURES.map(async (item) => ({
        name: item.name,
        mimeType: item.mimeType,
        buffer: await readFile(new URL(item.path, import.meta.url)),
      })),
    );
    await page.locator("input.attachment-input").setInputFiles(files);
    const tray = page.getByRole("region", { name: "Staged attachments" });
    await expect(tray.getByText("3 attachments")).toBeVisible();
    await video.pause(1200);

    const sendAsSet = tray.getByRole("checkbox", { name: "Send as a set" });
    await expect(sendAsSet).toBeEnabled();
    await sendAsSet.click();
    await expect(sendAsSet).toBeChecked();
    await video.caption("Send as a set is checked; click Send to submit one media_batch set");
    await video.pause(1000);

    await page.locator("button.send-btn").click();
    const sentCollage = page.locator(".media-collage-message.own .media-collage-grid.layout-3");
    await expect(sentCollage).toBeVisible();
    await expect(sentCollage.locator(".media-collage-tile")).toHaveCount(3);
    await expect(sentCollage.locator(".ui-play-badge")).toHaveCount(1);
    await expect(sentCollage.locator("img.media-preview, video.media-collage-local-preview")).toHaveCount(3);
    await video.caption("All three items land in chat as one outgoing collage");
    await video.pause(1400);

    await video.chapter("Open in carousel", "Clicking any tile opens the unchanged flat conversation viewer");
    const secondTile = sentCollage.locator(".media-collage-tile").nth(1);
    await secondTile.click();
    const lightbox = page.locator("dialog.photo-viewer[open]");
    await expect(lightbox).toBeVisible();
    await video.caption("The flat carousel opens directly at the clicked video item");
    await video.pause(1400);

    await lightbox.getByRole("button", { name: "Show message" }).click();
    await expect(lightbox).toHaveCount(0);
    await expect(page.locator(".media-collage-message.own.quote-target")).toBeVisible();
    await video.caption("Show message jumps back to and highlights the collage bubble");
    await video.pause(1500);
    await video.caption(null);
  },
};
