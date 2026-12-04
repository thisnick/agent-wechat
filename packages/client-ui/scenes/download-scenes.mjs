import { WECHAT_APP_SUBTYPE, WECHAT_MESSAGE_TYPE } from "@agent-wechat/shared";
import { ACCOUNT } from "./accounts.mjs";
import { standardWorld } from "./shared.mjs";

async function downloadWorld(sim) {
  const world = await standardWorld(sim);
  await sim.advance(20);
  await sim.media(world.mei, "video");
  await sim.advance(20);
  await sim.media(world.mei, "voice");
  await sim.advance(20);
  await sim.media(world.mei, "file");
  await sim.settled(world.mei, 8);
  const mei = await sim.messages(world.mei);
  return {
    ...world,
    video: mei.find((m) => m.type === WECHAT_MESSAGE_TYPE.VIDEO).id,
    voice: mei.find((m) => m.type === WECHAT_MESSAGE_TYPE.VOICE).id,
    file: mei.find(
      (m) =>
        m.type === WECHAT_MESSAGE_TYPE.APP &&
        m.appMessageType === WECHAT_APP_SUBTYPE.FILE,
    ).id,
  };
}

async function openMessageSelection(page, messageId) {
  const msg = page.locator(`article[data-message-id="${messageId}"]`);
  await msg.scrollIntoViewIfNeeded();
  const more = msg.locator('summary[aria-label="More message actions"]');
  await more.focus();
  await more.click();
  await msg.getByRole("button", { name: "Select messages" }).click();
}

export const downloadScenes = [
  {
    name: "download-multiselect-voice",
    route: "chat",
    description:
      "Multi-select mode with a voice note selected so Download is enabled while Forward is disabled with a hint.",
    viewports: ["desktop"],
    setup: downloadWorld,
    target: (world) => ({ account: ACCOUNT.id, thread: world.mei }),
    ready: async ({ page, expect, world }) => {
      await expect(page.locator(`article[data-message-id="${world.voice}"]`)).toBeVisible();
    },
    actions: async ({ page, expect, world }) => {
      await openMessageSelection(page, world.voice);
      const textRow = page.locator(".message-select-row", {
        hasText: "I booked the place near the station",
      });
      await textRow.getByRole("checkbox").click();
      const bar = page.getByRole("region", { name: "Message selection actions" });
      await expect(bar).toBeVisible();
      await expect(bar.getByRole("button", { name: "Download" })).toBeEnabled();
      await expect(bar.getByRole("button", { name: "Forward one by one" })).toBeDisabled();
      await expect(
        bar.getByText("Voice notes and WeCom cards cannot be forwarded, but can be downloaded."),
      ).toBeVisible();
    },
  },
  {
    name: "download-preview-dialog",
    route: "chat",
    description:
      "Download messages preview dialog showing ZIP summary, Original files toggle ON by default, automatic fallback notice, and per-item file list.",
    viewports: ["desktop"],
    setup: downloadWorld,
    target: (world) => ({ account: ACCOUNT.id, thread: world.mei }),
    ready: async ({ page, expect, world }) => {
      await expect(page.locator(`article[data-message-id="${world.voice}"]`)).toBeVisible();
    },
    actions: async ({ page, expect, world }) => {
      await openMessageSelection(page, world.voice);
      for (const id of [world.booked, world.photo, world.video]) {
        const row = page.locator(".message-select-row", {
          has: page.locator(`article[data-message-id="${id}"]`),
        });
        await row.getByRole("checkbox").click();
      }
      const bar = page.getByRole("region", { name: "Message selection actions" });
      await bar.getByRole("button", { name: "Download" }).click();
      const dialog = page.getByRole("dialog", { name: "Download messages" });
      await expect(dialog).toBeVisible();
      await expect(dialog.getByText("ZIP archive")).toBeVisible();
      await expect(dialog.getByText("Includes messages.txt and manifest.json")).toBeVisible();
      await expect(dialog.getByText("Original files when available")).toBeVisible();
      await expect(dialog.getByRole("button", { name: "Download ZIP" })).toBeEnabled();
    },
  },
];
