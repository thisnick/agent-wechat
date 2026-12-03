// Clicking a member's avatar in a group chat opens their contact card.
import { ACCOUNT } from "../scenes/accounts.mjs";
import { standardWorld } from "../scenes/scenes.mjs";

export default {
  description: "Clicking a member's avatar in a group chat opens their contact card to inspect details or jump to a direct chat.",
  viewport: "desktop",
  setup: standardWorld,
  route: "chat",
  target: (world) => ({ account: ACCOUNT.id, thread: world.group }),
  ready: async ({ page, expect }) => {
    const conversation = page.getByRole("region", { name: "Conversation" });
    await expect(conversation.getByText("Who is driving on Saturday?")).toBeVisible();
    await expect(conversation.getByText("I can take my car, it fits four")).toBeVisible();
    await expect(conversation.getByRole("button", { name: "Open contact card for Mei Chen", exact: true }).first()).toBeVisible();
    await expect(conversation.getByRole("button", { name: "Open contact card for Daniel Park", exact: true })).toBeVisible();
  },
  run: async ({ page, expect, video }) => {
    const conversation = page.getByRole("region", { name: "Conversation" });
    const card = page.getByRole("dialog", { name: "Contact details" });

    await video.chapter("Open a contact card", "Click a member's avatar next to their message in a group chat");
    await video.caption("Clicking Mei Chen's avatar opens her contact card directly from the chat");
    await conversation.getByRole("button", { name: "Open contact card for Mei Chen", exact: true }).first().click();
    await expect(card).toBeVisible();
    await expect(card.getByRole("heading", { name: "Mei Chen", exact: true })).toBeVisible();
    await expect(card.getByRole("textbox", { name: "Remark" })).toBeVisible();
    await video.pause(1800);
    await card.getByRole("button", { name: "Close", exact: true }).click();
    await expect(card).toHaveCount(0);
    await video.caption(null);

    await video.chapter("Jump to a direct chat", "Open another member's card and start messaging them");
    await video.caption("Click Daniel Park's avatar and choose Message to open the direct conversation");
    await conversation.getByRole("button", { name: "Open contact card for Daniel Park", exact: true }).click();
    await expect(card).toBeVisible();
    await expect(card.getByRole("heading", { name: "Daniel Park", exact: true })).toBeVisible();
    await video.pause(1100);
    await card.getByRole("button", { name: "Message", exact: true }).click();
    await expect(card).toHaveCount(0);
    await expect(page.getByRole("heading", { name: "Daniel Park", exact: true })).toBeVisible();
    await expect(conversation.getByText("The draft is ready for review")).toBeVisible();
    await video.caption(null);
    await video.pause(1800);
  },
};
