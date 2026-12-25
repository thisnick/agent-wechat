import { ACCOUNT } from "../scenes/accounts.mjs";
import { standardWorld } from "../scenes/scenes.mjs";

export default {
  description: "Pin the last message in a group with confirmation, jump from the pinned strip and side panel, and unpin it.",
  viewport: "desktop",
  setup: async (sim) => {
    const world = await standardWorld(sim);
    await sim.advance(30);
    await sim.inbound(world.group, "Meet at the north parking lot at 8:00 AM sharp.", { sender: "sim_mei" });
    await sim.settled(world.group, 5);
    const messages = await sim.messages(world.group);
    const lastMsg = messages.find((m) => m.body === "Meet at the north parking lot at 8:00 AM sharp.");
    if (!lastMsg) throw new Error("Expected seeded group message");
    return { ...world, lastMsg: lastMsg.id };
  },
  route: "chat",
  target: (world) => ({ account: ACCOUNT.id, thread: world.group }),
  ready: async ({ page, expect, world }) => {
    await expect(page.locator(`article[data-message-id="${world.lastMsg}"]`)).toBeVisible();
  },
  run: async ({ page, expect, world, video }) => {
    await video.chapter("Pin a message", "Open the last message menu above the composer and pin it for the group");
    const lastMsg = page.locator(`article[data-message-id="${world.lastMsg}"]`);
    await lastMsg.hover();
    await lastMsg.locator('summary[aria-label="More message actions"]').click();
    await expect(page.getByRole("menu").getByRole("button", { name: "Pin in group" })).toBeVisible();
    await video.pause(700);
    await page.getByRole("menu").getByRole("button", { name: "Pin in group" }).click();

    const confirmDialog = page.getByRole("dialog", { name: "Pin message" });
    await expect(confirmDialog).toBeVisible();
    await video.pause(600);
    await confirmDialog.getByRole("button", { name: "Pin", exact: true }).click();
    await expect(confirmDialog).toBeHidden();

    const banner = page.getByRole("region", { name: "Pinned messages" });
    await expect(banner).toBeVisible();
    await video.pause(900);

    await video.chapter("View and unpin", "Open Pinned messages from the strip, jump to the message, and unpin it");
    await banner.getByRole("button", { name: "1 pinned" }).click();
    const panel = page.getByRole("complementary", { name: "Conversation details" });
    await expect(panel.getByText("1 / 5")).toBeVisible();
    await video.pause(600);
    await panel.locator(".group-pin-item-main").first().click();
    await video.pause(600);

    await panel.getByRole("button", { name: "Unpin message" }).click();
    const unpinDialog = page.getByRole("dialog", { name: "Unpin message" });
    await expect(unpinDialog).toBeVisible();
    await video.pause(600);
    await unpinDialog.getByRole("button", { name: "Unpin", exact: true }).click();
    await expect(unpinDialog).toBeHidden();
    await expect(panel.getByText("No pinned messages yet.")).toBeVisible();
    await video.pause(1200);
  },
};
