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
  {
    name: "chat-row-mark-unread-menu",
    route: "chats",
    description: "Conversation row menu showing Mark as unread at the top above Pin and Mute.",
    viewports: ["desktop", "narrow"],
    setup: async (sim) => {
      const world = await standardWorld(sim);
      await sim.markRead(world.mei);
      return world;
    },
    target: () => ({ account: ACCOUNT.id }),
    ready: async ({ page, expect }) => {
      await expect(row(page, "Mei Chen")).toBeVisible();
      await expect(row(page, "Mei Chen").locator(".count")).toHaveCount(0);
    },
    actions: async ({ page, expect }) => {
      const meiRow = page.locator('.thread-list-item[data-thread-id="sim_mei"]');
      await meiRow.hover();
      await meiRow.getByRole("button", { name: "More actions", exact: true }).click();
      const menu = page.getByRole("menu", { name: "Actions for Mei Chen" });
      await expect(menu).toBeVisible();
      await expect(menu.getByRole("menuitem", { name: "Mark as unread", exact: true })).toBeVisible();
    },
  },
  {
    name: "chat-row-mark-unread-toggle",
    route: "chats",
    description: "Marking a read chat unread from the row menu adds its badge and flips the menu action to Mark as read.",
    viewports: ["desktop"],
    coveredBy: "chat-list",
    setup: async (sim) => {
      const world = await standardWorld(sim);
      await sim.markRead(world.mei);
      return world;
    },
    target: () => ({ account: ACCOUNT.id }),
    ready: async ({ page, expect }) => {
      await expect(row(page, "Mei Chen")).toBeVisible();
      await expect(row(page, "Mei Chen").locator(".count")).toHaveCount(0);
    },
    actions: async ({ page, expect }) => {
      const meiItem = page.locator('.thread-list-item[data-thread-id="sim_mei"]');
      await meiItem.hover();
      await meiItem.getByRole("button", { name: "More actions", exact: true }).click();
      await page.getByRole("menuitem", { name: "Mark as unread", exact: true }).click();
      await expect(row(page, "Mei Chen").locator(".count")).toHaveText("1");
      await meiItem.hover();
      await meiItem.getByRole("button", { name: "More actions", exact: true }).click();
      await expect(page.getByRole("menuitem", { name: "Mark as read", exact: true })).toBeVisible();
      await page.getByRole("menuitem", { name: "Mark as read", exact: true }).click();
      await expect(page.getByRole("menu")).toHaveCount(0);
      await page.mouse.move(0, 0);
      await expect(row(page, "Mei Chen").locator(".count")).toHaveCount(0);
      await expect(page.locator(".thread-info-card")).toHaveCount(0);
    },
  },
  {
    name: "chat-row-mark-unread-partial",
    route: "chats",
    description: "Partial remote-sync warning with Retry shown under a chat row when marking unread succeeds locally but fails to notify other devices.",
    viewports: ["desktop"],
    setup: async (sim) => {
      const world = await standardWorld(sim);
      await sim.markRead(world.mei);
      return world;
    },
    target: () => ({ account: ACCOUNT.id }),
    prepare: async ({ page }) => {
      await page.route(/\/v1\/accounts\/[^/]+\/threads\/sim_mei\/unread-mark$/, async (route) => {
        const response = await route.fetch();
        const body = await response.json();
        await route.fulfill({ response, json: { ...body, remoteSync: "failed", serviceCode: null } });
      });
    },
    ready: async ({ page, expect }) => {
      await expect(row(page, "Mei Chen")).toBeVisible();
      await expect(row(page, "Mei Chen").locator(".count")).toHaveCount(0);
    },
    actions: async ({ page, expect }) => {
      const meiItem = page.locator('.thread-list-item[data-thread-id="sim_mei"]');
      await meiItem.hover();
      await meiItem.getByRole("button", { name: "More actions", exact: true }).click();
      await page.getByRole("menuitem", { name: "Mark as unread", exact: true }).click();
      // Closing the menu leaves the pointer over Mei Chen's row, starting the 450 ms hover-card
      // timer. Move the pointer off the row and ensure the card is absent before capture; focus
      // stays on the More button so the row actions remain visible.
      await expect(page.getByRole("menu")).toHaveCount(0);
      await page.mouse.move(0, 0);
      await expect(row(page, "Mei Chen").locator(".count")).toHaveText("1");
      await expect(meiItem.getByRole("alert")).toContainText("Marked unread here, but could not notify other devices.");
      await expect(meiItem.getByRole("button", { name: "Retry", exact: true })).toBeVisible();
      await expect(page.locator(".thread-info-card")).toHaveCount(0);
    },
  },
];
