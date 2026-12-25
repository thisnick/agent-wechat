import { ACCOUNT } from "../scenes/accounts.mjs";
import { standardWorld } from "../scenes/scenes.mjs";
import { row } from "../scenes/shared.mjs";

export default {
  description: "Mark a read chat unread from the conversation row menu, then clear the badge with Mark as read.",
  viewport: "desktop",
  setup: async (sim) => {
    const world = await standardWorld(sim);
    await sim.markRead(world.mei);
    return world;
  },
  route: "chats",
  target: () => ({ account: ACCOUNT.id }),
  ready: async ({ page, expect }) => {
    await expect(row(page, "Mei Chen")).toBeVisible();
    await expect(row(page, "Mei Chen").locator(".count")).toHaveCount(0);
  },
  run: async ({ page, expect, video }) => {
    const meiItem = page.locator('.thread-list-item[data-thread-id="sim_mei"]');

    await video.chapter("Mark a chat unread", "Open the row menu on a read conversation");
    await video.caption("Hover a chat and click ··· (or right-click) to open row actions");
    await meiItem.hover();
    await meiItem.getByRole("button", { name: "Actions for Mei Chen", exact: true }).click();
    const menu = page.getByRole("menu", { name: "Actions for Mei Chen" });
    await expect(menu).toBeVisible();
    await video.pause(700);

    await video.caption("Mark as unread adds the badge and updates category counts");
    await menu.getByRole("menuitem", { name: "Mark as unread", exact: true }).click();
    await expect(row(page, "Mei Chen").locator(".count")).toHaveText("1");
    await page.mouse.move(520, 120);
    await video.pause(1100);

    await video.caption("Re-open the menu to mark the chat as read without opening it");
    await meiItem.hover();
    await meiItem.getByRole("button", { name: "Actions for Mei Chen", exact: true }).click();
    await expect(menu.getByRole("menuitem", { name: "Mark as read", exact: true })).toBeVisible();
    await video.pause(700);
    await menu.getByRole("menuitem", { name: "Mark as read", exact: true }).click();
    await expect(row(page, "Mei Chen").locator(".count")).toHaveCount(0);
    await page.mouse.move(520, 120);
    await video.caption(null);
    await video.pause(900);
  },
};
