// A forwarded chat history (Combine and Forward): the card in a conversation and the
// viewer it opens, at the top level and in a nested history.
import { ACCOUNT } from "./accounts.mjs";
import { standardWorld } from "./shared.mjs";

export const HISTORY_TITLE = "Chat History of Daniel Park and Mei Chen";
export const NESTED_TITLE = "Chat History of Mei Chen and Lin Wei";

/** The standard chats, then a chat history Mei forwards, with its thumbnails cached. */
export async function chatHistoryWorld(sim) {
  const world = await standardWorld(sim);
  await sim.advance(30);
  await sim.media(world.mei, "chat_history");
  const messages = await sim.settled(world.mei, 6);
  const history = messages.find((message) => message.chatHistory);
  if (!history) throw new Error("The forwarded chat history has no items");
  await sim.warmChatHistory(history.id);
  return { ...world, history: history.id };
}

/** Opens the card's viewer and waits for both thumbnails. */
async function openViewer(page, expect) {
  await page.getByRole("button", { name: `Open ${HISTORY_TITLE}` }).click();
  const viewer = page.getByRole("dialog", { name: HISTORY_TITLE });
  await expect(viewer).toBeVisible();
  await expect(viewer.getByText("Here is everything for Saturday")).toBeVisible();
  await expect(viewer.locator("img.media-preview")).toHaveCount(2);
  return viewer;
}

const ready = async ({ page, expect }) => {
  const card = page.getByRole("button", { name: `Open ${HISTORY_TITLE}` });
  await expect(card).toBeVisible();
  await expect(card.getByText("Daniel Park: Here is everything for Saturday")).toBeVisible();
};

export const chatHistoryScenes = [
  {
    name: "chat-history-card",
    route: "chat",
    description: "A forwarded chat history in a conversation: a card with its title and first lines, each with its sender.",
    viewports: ["desktop", "narrow"],
    setup: chatHistoryWorld,
    target: (world) => ({ account: ACCOUNT.id, thread: world.mei }),
    ready,
  },
  {
    name: "chat-history-viewer",
    route: "chat",
    description:
      "The chat history viewer: each forwarded message with its sender and time, an image and video thumbnail, a file to download and a nested history.",
    viewports: ["desktop", "narrow"],
    setup: chatHistoryWorld,
    target: (world) => ({ account: ACCOUNT.id, thread: world.mei }),
    ready,
    actions: async ({ page, expect }) => {
      const viewer = await openViewer(page, expect);
      await expect(viewer.getByText("trip-itinerary.txt")).toBeVisible();
      await expect(viewer.getByRole("button", { name: `Open ${NESTED_TITLE}` })).toBeVisible();
    },
  },
  {
    name: "chat-history-nested",
    route: "chat",
    description: "A chat history nested in another, opened from the viewer with a way back to the outer history.",
    viewports: ["desktop"],
    setup: chatHistoryWorld,
    target: (world) => ({ account: ACCOUNT.id, thread: world.mei }),
    ready,
    actions: async ({ page, expect }) => {
      const viewer = await openViewer(page, expect);
      await viewer.getByRole("button", { name: `Open ${NESTED_TITLE}` }).click();
      const nested = page.getByRole("dialog", { name: NESTED_TITLE });
      await expect(nested.getByText("Is the lake trail open this weekend?")).toBeVisible();
      await expect(nested.getByRole("link", { name: /Lake trail conditions/ })).toBeVisible();
      await expect(nested.getByRole("button", { name: "Back" })).toBeVisible();
    },
  },
];
