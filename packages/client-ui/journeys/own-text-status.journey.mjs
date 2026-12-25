// Journey: view, set (with explicit audience preview), and clear a 24-hour personal status in Me Hub.
import { ACCOUNT } from "../scenes/accounts.mjs";
import { momentsWorld } from "../scenes/moments-scenes.mjs";

async function statusWorld(sim) {
  const world = await momentsWorld(sim);
  await sim.client.ownProfile(ACCOUNT.id, { refresh: true });
  return world;
}

export default {
  description: "Set a 24-hour personal status with explicit audience visibility in Me Hub, confirm how it displays, and clear it.",
  viewport: "desktop",
  setup: statusWorld,
  route: "me",
  target: () => ({ account: ACCOUNT.id }),
  ready: async ({ page, expect }) => {
    await expect(page.getByRole("heading", { name: "Me", exact: true })).toBeVisible();
    await expect(page.getByRole("button", { name: "Set status" })).toBeVisible();
  },
  run: async ({ page, expect, video }) => {
    await video.chapter("Open status editor", "Me Hub starts with no active 24-hour status");
    await video.pause(600);
    await page.getByRole("button", { name: "Set status" }).click();
    const dialog = page.getByRole("dialog", { name: "24-Hour Status" });
    await expect(dialog).toBeVisible();
    await expect(dialog.getByRole("button", { name: "Coffee" })).toBeVisible();

    await video.chapter("Pick an icon and message", "Choose Coffee and write optional text");
    await dialog.getByRole("button", { name: "Coffee" }).click();
    const textInput = dialog.getByLabel("Status text (optional)");
    await textInput.click();
    await video.type(textInput, "Afternoon pour-over");
    await video.pause(500);

    await video.chapter("Check who can see it", "Limit visibility to Only me before posting");
    await dialog.getByRole("button", { name: /^Visibility:/i }).click();
    await dialog.getByRole("button", { name: "Only me" }).click();
    await expect(dialog.getByRole("status")).toContainText("Visible to: Only me");
    await video.pause(900);

    await video.chapter("Post and view status", "Active status appears with audience and 24-hour expiry");
    await dialog.getByRole("button", { name: "Post status" }).click();
    await expect(dialog).toBeHidden();
    const statusCard = page.getByRole("region", { name: "Status" });
    await expect(statusCard).toContainText("Coffee");
    await expect(statusCard).toContainText("Afternoon pour-over");
    await expect(statusCard).toContainText("Visible to: Only me");
    await video.pause(1400);

    await video.chapter("Clear status", "End the active status immediately");
    await statusCard.getByRole("button", { name: "Clear" }).click();
    await expect(statusCard.getByRole("button", { name: "Set status" })).toBeVisible();
    await video.pause(1000);
  },
};
