// Temporary PR journey: click a shared Mini Program card to inspect live metadata and download its .wxapkg archive.
import { ACCOUNT } from "../scenes/accounts.mjs";
import { standardWorld } from "../scenes/scenes.mjs";

export default {
  description: "Click a shared Mini Program card in chat, inspect live metadata, and download the raw .wxapkg archive.",
  viewport: "desktop",
  setup: async (sim) => {
    const world = await standardWorld(sim);
    await sim.advance(30);
    await sim.media(world.mei, "mini_program");
    await sim.settled(world.mei, 6);
    return world;
  },
  route: "chat",
  target: (world) => ({ account: ACCOUNT.id, thread: world.mei }),
  ready: async ({ page, expect }) => {
    await expect(page.getByRole("button", { name: /Inspect Mini Program/ })).toBeVisible();
  },
  run: async ({ page, expect, video }) => {
    await video.chapter("Mini Program info", "Select a shared Mini Program card to inspect live metadata");
    await page.getByRole("button", { name: /Inspect Mini Program/ }).click();
    const dialog = page.getByRole("dialog", { name: "Mini Program info" });
    await expect(dialog).toBeVisible();
    await expect(dialog.getByText("wx0123456789abcdef")).toBeVisible();
    await video.pause(1200);

    await video.caption("Download the verified raw .wxapkg package archive");
    await dialog.getByRole("button", { name: "Download .wxapkg" }).click();
    await expect(dialog.getByText(/Saved wx0123456789abcdef-7\.wxapkg/)).toBeVisible();
    await video.pause(1500);
  },
};
