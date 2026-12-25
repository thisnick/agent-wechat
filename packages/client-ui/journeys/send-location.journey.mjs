// Temporary PR journey: open Send location from the composer, enter a pin, and send it to the chat.
import { ACCOUNT } from "../scenes/accounts.mjs";
import { standardWorld } from "../scenes/scenes.mjs";

export default {
  description: "Open Send location from the composer, enter a place name and coordinates, and send the location card.",
  viewport: "desktop",
  setup: standardWorld,
  route: "chat",
  target: (world) => ({ account: ACCOUNT.id, thread: world.group }),
  ready: async ({ page, expect }) => {
    await expect(page.getByRole("button", { name: "Send location" })).toBeVisible();
  },
  run: async ({ page, expect, video }) => {
    await video.chapter("Send a location", "Open Send location from the message composer");
    await page.getByRole("button", { name: "Send location" }).click();
    const dialog = page.getByRole("dialog", { name: "Send location" });
    await expect(dialog).toBeVisible();
    await video.pause(800);

    await video.caption("Enter place name, optional address, and WGS-84 coordinates");
    await dialog.getByLabel("Place name").fill("Ferry Building");
    await dialog.getByLabel(/Address/).fill("1 Ferry Building, San Francisco");
    await dialog.getByLabel("Latitude").fill("37.7955");
    await dialog.getByLabel("Longitude").fill("-122.3937");
    await video.pause(900);

    await video.caption("Send the pin to the conversation");
    await dialog.getByRole("button", { name: "Send location" }).click();
    await expect(dialog).toBeHidden();
    await expect(page.locator(".location-card", { hasText: "Ferry Building" })).toBeVisible();
    await video.pause(1500);
  },
};
