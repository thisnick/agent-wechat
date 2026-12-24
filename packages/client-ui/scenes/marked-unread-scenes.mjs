import { ACCOUNT } from "./accounts.mjs";
import { row, standardWorld } from "./shared.mjs";

/** The standard world, where the account has read Daniel's chat and then marked it unread on its phone. */
async function markedWorld(sim) {
  const world = await standardWorld(sim);
  await sim.markRead(world.daniel);
  await sim.markUnreadElsewhere(world.daniel);
  return world;
}

async function marked({ page, expect }) {
  await expect(row(page, "Daniel Park").locator(".count")).toHaveText("1");
}

export const markedUnreadScenes = [
  {
    name: "chat-marked-unread",
    route: "chats",
    description: "A chat marked unread on the phone after it was read: its row shows a badge of 1, and opening the chat clears it.",
    viewports: ["desktop"],
    coveredBy: "chat-list",
    setup: markedWorld,
    target: () => ({ account: ACCOUNT.id }),
    ready: marked,
  },
  {
    name: "chat-marked-unread-opened",
    route: "chats",
    description: "Opening a chat marked unread removes the mark and its badge.",
    viewports: ["desktop"],
    coveredBy: "chat-list",
    setup: markedWorld,
    target: () => ({ account: ACCOUNT.id }),
    ready: marked,
    actions: async ({ page, expect }) => {
      await row(page, "Daniel Park").click();
      await expect(row(page, "Daniel Park").locator(".count")).toHaveCount(0);
    },
  },
];
