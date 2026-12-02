// Walkthrough: forward a single message with a note, then multi-select and combine-forward messages.
import { ACCOUNT } from "../scenes/accounts.mjs";
import { standardWorld } from "../scenes/scenes.mjs";

export default {
  description: "Forward a single message with a note, then multi-select and combine-forward messages to another chat.",
  viewport: "desktop",
  setup: standardWorld,
  route: "chat",
  target: (world) => ({ account: ACCOUNT.id, thread: world.mei }),
  ready: async ({ page, expect, world }) => {
    const bookedMsg = page.locator(`article[data-message-id="${world.booked}"]`);
    await expect(bookedMsg).toBeVisible();
    await expect(bookedMsg.getByRole("button", { name: "Forward" })).toBeAttached();
  },
  run: async ({ page, expect, world, video }) => {
    const conversation = page.getByRole("region", { name: "Conversation" });

    await video.chapter("Single-message forward", "Forward one message from the hover toolbar with a note");
    const bookedMsg = page.locator(`article[data-message-id="${world.booked}"]`);
    await bookedMsg.hover();
    await bookedMsg.getByRole("button", { name: "Forward" }).click();

    const dialog = page.getByRole("dialog", { name: "Forward messages" });
    await expect(dialog).toBeVisible();
    await dialog.getByRole("option", { name: /Daniel Park/ }).click();
    const noteInput = dialog.getByPlaceholder("Leave a message…");
    await noteInput.click();
    await video.type(noteInput, "Here is the lunch spot");
    await video.pause(400);
    await dialog.getByRole("button", { name: /Forward to Daniel Park/ }).click();

    await expect(dialog).toBeHidden();
    await expect(conversation.getByText("I booked the place near the station")).toBeVisible();
    await expect(conversation.getByText("Here is the lunch spot")).toBeVisible();
    await video.pause(1200);

    await video.chapter("Combine and forward", "Multi-select messages and send a combined chat-history record");
    await page.locator(".chat-row").filter({ has: page.getByText("Mei Chen", { exact: true }) }).click();
    await expect(conversation.getByText("Are we still on for lunch tomorrow?")).toBeVisible();

    const meiMsg = page.locator(`article[data-message-id="${world.booked}"]`);
    await meiMsg.hover();
    await meiMsg.locator('summary[aria-label="More message actions"]').click();
    await meiMsg.getByRole("button", { name: "Select messages" }).click();

    const firstRow = page.locator(".message-select-row", {
      hasText: "Are we still on for lunch tomorrow?",
    });
    await firstRow.getByRole("checkbox").click();

    const bar = page.getByRole("region", { name: "Message selection actions" });
    await expect(bar.getByText("2 messages selected")).toBeVisible();
    await video.pause(500);
    await bar.getByRole("button", { name: "Combine and forward" }).click();

    await expect(dialog).toBeVisible();
    const titleInput = dialog.getByLabel("Chat history title (optional)");
    await titleInput.click();
    await video.type(titleInput, "Lunch plans");
    await dialog.getByRole("option", { name: /Weekend trip/ }).click();
    await video.pause(400);
    await dialog.getByRole("button", { name: /Forward to Weekend trip/ }).click();

    await expect(dialog).toBeHidden();
    await expect(conversation.getByText(/Lunch plans/)).toBeVisible();
    await video.pause(1500);
  },
};
