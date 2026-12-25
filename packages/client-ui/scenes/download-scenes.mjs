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
  const media = {
    video: mei.find((m) => m.type === WECHAT_MESSAGE_TYPE.VIDEO).id,
    voice: mei.find((m) => m.type === WECHAT_MESSAGE_TYPE.VOICE).id,
    file: mei.find((m) => m.type === WECHAT_MESSAGE_TYPE.APP && m.appMessageType === WECHAT_APP_SUBTYPE.FILE).id,
  };
  // The hub fetches the video by itself about a second after it arrives; until then the
  // download preview lists it as "From WeChat".
  await sim.autoDownloaded(Object.values(media));
  return { ...world, ...media };
}

async function openMessageSelection(page, messageId) {
  const msg = page.locator(`article[data-message-id="${messageId}"]`);
  await msg.scrollIntoViewIfNeeded();
  const more = msg.locator('summary[aria-label="More message actions"]');
  await more.focus();
  await more.click();
  await msg.getByRole("menuitem", { name: "Select messages" }).click();
}

export const downloadScenes = [
  {
    name: "download-preview-dialog",
    route: "chat",
    description: "Streamlined download messages preview dialog with Original files toggle, hover tooltip, file list, and compressed-only notice.",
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
      await expect(dialog.getByText("Original files when available")).toBeVisible();
      await dialog.getByRole("button", { name: "About original files" }).hover();
      await expect(
        dialog.getByRole("tooltip", {
          name: "Automatically falls back to the best available copy if an original is missing or expired.",
        }),
      ).toBeVisible();
      await page.mouse.move(0, 0);
      await expect(dialog.getByText("1 item is compressed only")).toBeVisible();
      await expect(dialog.getByRole("button", { name: "Download ZIP" })).toBeEnabled();
    },
  },
];
