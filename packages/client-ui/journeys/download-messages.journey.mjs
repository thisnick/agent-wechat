// Temporary journey recording multi-select message download end to end.
// Delete in a follow-up commit once CI posts the video on the PR (per AGENTS.md).
import { WECHAT_MESSAGE_TYPE } from "@agent-wechat/shared";
import { ACCOUNT } from "../scenes/accounts.mjs";
import { standardWorld } from "../scenes/scenes.mjs";

export default {
  description:
    "Select mixed messages (text, photo, video and voice note), inspect the download preview with Original files enabled and automatic fallback, and download the ZIP bundle.",
  viewport: "desktop",
  setup: async (sim) => {
    const world = await standardWorld(sim);
    await sim.advance(20);
    await sim.media(world.mei, "video");
    await sim.advance(20);
    await sim.media(world.mei, "voice");
    await sim.settled(world.mei, 7);
    const mei = await sim.messages(world.mei);
    return {
      ...world,
      video: mei.find((m) => m.type === WECHAT_MESSAGE_TYPE.VIDEO).id,
      voice: mei.find((m) => m.type === WECHAT_MESSAGE_TYPE.VOICE).id,
    };
  },
  route: "chat",
  target: (world) => ({ account: ACCOUNT.id, thread: world.mei }),
  ready: async ({ page, expect, world }) => {
    await expect(page.locator(`article[data-message-id="${world.voice}"]`)).toBeVisible();
  },
  run: async ({ page, expect, world, video }) => {
    await video.chapter("Select messages", "Enter multi-select mode and pick mixed messages");
    const voiceMsg = page.locator(`article[data-message-id="${world.voice}"]`);
    await voiceMsg.scrollIntoViewIfNeeded();
    const moreBtn = voiceMsg.locator('summary[aria-label="More message actions"]');
    await moreBtn.focus();
    await moreBtn.click();
    await voiceMsg.getByRole("button", { name: "Select messages" }).click();
    await video.pause(500);

    for (const id of [world.booked, world.photo, world.video]) {
      const row = page.locator(".message-select-row", {
        has: page.locator(`article[data-message-id="${id}"]`),
      });
      await row.getByRole("checkbox").click();
      await video.pause(350);
    }

    const bar = page.getByRole("region", { name: "Message selection actions" });
    await expect(bar.getByRole("button", { name: "Download" })).toBeEnabled();
    await expect(bar.getByRole("button", { name: "Forward one by one" })).toBeDisabled();
    await video.caption("Voice notes disable Forward while Download stays enabled");
    await video.pause(1200);
    await video.caption(null);

    await video.chapter("Preview download", "Inspect archive contents, quality toggle and fallbacks");
    await bar.getByRole("button", { name: "Download" }).click();
    const dialog = page.getByRole("dialog", { name: "Download messages" });
    await expect(dialog).toBeVisible();
    await expect(dialog.getByText("ZIP archive")).toBeVisible();
    await expect(dialog.getByRole("button", { name: "Download ZIP" })).toBeEnabled();
    await video.pause(1200);

    const originalsToggle = dialog.getByRole("checkbox");
    await originalsToggle.click();
    await video.pause(900);
    await originalsToggle.click();
    await expect(dialog.getByRole("button", { name: "Download ZIP" })).toBeEnabled();
    await video.pause(900);

    await video.chapter("Download ZIP", "Retrieve missing media from WeChat and save");
    const [download] = await Promise.all([
      page.waitForEvent("download"),
      dialog.getByRole("button", { name: "Download ZIP" }).click(),
    ]);
    await expect(download.suggestedFilename()).toMatch(/\.zip$/);
    await expect(dialog).toBeHidden();
    await video.pause(1200);
  },
};
