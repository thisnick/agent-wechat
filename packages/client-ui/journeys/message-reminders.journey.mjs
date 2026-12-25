// Temporary PR journey: schedule a message reminder, view it in the Messages header popover, and remove it.
import { ACCOUNT } from "../scenes/accounts.mjs";
import { standardWorld } from "../scenes/scenes.mjs";

export default {
  description: "Set a reminder from a message menu, inspect it in the Reminders popover, and remove it.",
  viewport: "desktop",
  setup: async (sim) => {
    const world = await standardWorld(sim);
    await sim.advance(30);
    await sim.inbound(world.mei, "Remember to submit the Q4 travel receipts before Friday at 5 PM!");
    const msgs = await sim.settled(world.mei, 6);
    const receipt = msgs.find((m) => m.body?.includes("Q4 travel receipts"));
    return { ...world, receiptId: receipt.id };
  },
  route: "chat",
  target: (world) => ({ account: ACCOUNT.id, thread: world.mei }),
  ready: async ({ page, expect, world }) => {
    await expect(page.locator(`article[data-message-id="${world.receiptId}"]`)).toBeVisible();
  },
  run: async ({ page, expect, world, video }) => {
    const msg = page.locator(`article[data-message-id="${world.receiptId}"]`);

    await video.chapter("Message reminders", "Open More → Remind me… on any eligible message");
    await msg.hover();
    await msg.locator("details.message-menu > summary").click();
    await msg.getByRole("button", { name: "Remind me…" }).click();
    const dialog = page.getByRole("dialog", { name: "Remind me" });
    await expect(dialog).toBeVisible();
    await video.pause(1000);

    await video.caption("Pick a reminder time and save");
    await dialog.getByLabel("Date", { exact: true }).fill("2029-12-26");
    await dialog.getByLabel("Time", { exact: true }).fill("09:00");
    await video.pause(700);
    await dialog.getByRole("button", { name: "Set reminder" }).click();

    const popover = page.getByRole("dialog", { name: "Message reminders" });
    await expect(popover).toBeVisible();
    await expect(popover.getByText("Q4 travel receipts")).toBeVisible();
    await video.pause(1400);

    await video.caption("Remove a scheduled reminder from the popover");
    await popover.getByRole("button", { name: "Remove reminder" }).click();
    await expect(popover.getByText("No upcoming message reminders.")).toBeVisible();
    await video.pause(1200);
  },
};
