import { ACCOUNT } from "../scenes/accounts.mjs";
import { standardWorld } from "../scenes/scenes.mjs";

export default {
  description: "Star a favorite from the detail topbar, filter the sidebar to Starred items, and unstar it.",
  viewport: "desktop",
  setup: async (sim) => {
    const base = await standardWorld(sim);
    const { items } = await sim.seedFavorites();
    const chatHistory = items.find((item) => item.type === "chat_history");
    if (!chatHistory) throw new Error("Seeded favorites missing chat_history");
    return { ...base, chatHistoryFavoriteId: String(chatHistory.id) };
  },
  route: "favorite",
  target: (world) => ({ account: ACCOUNT.id, favorite: world.chatHistoryFavoriteId }),
  ready: async ({ page, expect }) => {
    await expect(page.locator(".fav-detail-card").getByRole("heading", { name: "Weekend Trail Crew" })).toBeVisible();
    await expect(page.getByRole("button", { name: "Star", exact: true })).toBeVisible();
  },
  run: async ({ page, expect, video }) => {
    await video.chapter("Star a favorite", "Star an item and filter Favorites by Starred");
    await video.caption("Click Star in the detail topbar to mark an important favorite");
    await video.pause(600);
    await page.getByRole("main").getByRole("button", { name: "Star", exact: true }).click();
    const starredBtn = page.getByRole("main").getByRole("button", { name: "Starred", exact: true });
    await expect(starredBtn).toHaveAttribute("aria-pressed", "true");
    await expect(page.locator(".fav-row-star")).toHaveCount(1);
    await video.pause(900);

    await video.caption("Filter the sidebar with the Starred chip (?starred=true)");
    const filterChip = page.locator(".fav-filters").getByRole("button", { name: "Starred", exact: true });
    await filterChip.click();
    await expect(filterChip).toHaveAttribute("aria-pressed", "true");
    await expect(page.locator(".fav-row")).toHaveCount(1);
    await video.pause(1000);

    await video.caption("Clear the filter and click Starred again to remove the star");
    await page.locator(".fav-filters").getByRole("button", { name: "All", exact: true }).click();
    await expect(page.locator(".fav-row").first()).toBeVisible();
    await video.pause(500);
    await page.locator(".fav-star-btn").click();
    await expect(page.locator(".fav-star-btn")).toHaveAttribute("aria-pressed", "false");
    await expect(page.locator(".fav-row-star")).toHaveCount(0);
    await video.caption(null);
    await video.pause(900);
  },
};
