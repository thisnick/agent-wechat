import { ACCOUNT, SPARE } from "./accounts.mjs";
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

/** Follows a link inside the app, as a desktop notification, Back or Forward does. `path` starts at the account. */
async function follow(page, path) {
  await page.evaluate((path) => {
    location.hash = location.hash.replace(/^(#\/[^/]+)\/.*$/, `$1/${path}`);
  }, path);
}

/**
 * Follows links from Favorites, ending at Daniel's chat, and asserts that the newest chat,
 * selected behind Favorites but never shown, is still unread. The list can show a saved count
 * for a moment, so this also checks that the page never asked the hub to mark that chat read.
 */
async function expectNewestChatLeftUnread({ page, expect, world }, ...links) {
  const reads = [];
  page.on("request", (request) => {
    if (request.method() === "POST" && request.url().endsWith("/read-state")) reads.push(decodeURIComponent(request.url()));
  });
  for (const link of links) {
    await follow(page, link.path);
    await expect(page.locator(".chat-header").getByRole("heading", { name: link.shows })).toBeVisible();
  }
  await expect(row(page, "Daniel Park").locator(".count")).toHaveCount(0);
  await expect(row(page, "Weekend trip").locator(".count")).toHaveText("3");
  expect(reads.filter((url) => url.includes(`/${ACCOUNT.id}/threads/${world.group}/`))).toEqual([]);
}

const danielsChat = { path: `${ACCOUNT.id}/chats/sim_daniel`, shows: "Daniel Park" };

const favoritesShown = async ({ page, expect }) => {
  await expect(page.getByRole("heading", { name: "No saved favorites yet" })).toBeVisible();
};

export const markedUnreadScenes = [
  {
    name: "chat-unread-link-to-another",
    route: "favorites",
    description: "Following a link from Favorites to one chat leaves the chat that was selected behind Favorites unread.",
    viewports: ["desktop"],
    coveredBy: "chat-list",
    setup: standardWorld,
    target: () => ({ account: ACCOUNT.id }),
    ready: favoritesShown,
    actions: (scene) => expectNewestChatLeftUnread(scene, danielsChat),
  },
  {
    name: "chat-unread-link-to-another-account",
    route: "favorites",
    description: "Following a link from Favorites to another account leaves the chat that was selected behind Favorites unread.",
    viewports: ["desktop"],
    coveredBy: "chat-list",
    setup: async (sim) => {
      const world = await standardWorld(sim);
      await sim.addAccount(SPARE);
      await sim.signIn(SPARE);
      return world;
    },
    target: () => ({ account: ACCOUNT.id }),
    ready: favoritesShown,
    // The other account opens the only chat it has.
    actions: (scene) => expectNewestChatLeftUnread(scene, { path: `${SPARE.id}/chats`, shows: "Mei Chen" }, danielsChat),
  },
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
