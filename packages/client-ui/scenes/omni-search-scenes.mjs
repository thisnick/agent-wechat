// Visual scenes for expanded OmniSearch across local types (Contacts, Groups, Messages,
// Favorites, Moments, Official Accounts, Articles) and explicit tagged On WeChat lookups.
import { ACCOUNT } from "./accounts.mjs";
import { officialAccountsWorld } from "./official-accounts-scenes.mjs";
import { row } from "./shared.mjs";

/** World with chats, Favorites, cached Moments, and Official Accounts + saved articles. */
export async function searchEverythingWorld(sim) {
  return sim.snapshot("search-everything", async () => {
    const world = await officialAccountsWorld(sim);
    await sim.seedFavorites();
    await sim.advance(60);
    await sim.momentPost({
      author: "sim_mei",
      text: "Bookmarking this weekend trail loop for Saturday.",
      location: { name: "Marin Headlands", city: "San Francisco" },
    });
    // Load page 1 once during setup so the post is cached locally in sns.db.
    await sim.client.moments(ACCOUNT.id, { limit: 10 });
    return world;
  });
}

export const omniSearchScenes = [
  {
    name: "omni-search-everything-local",
    route: "chats",
    description:
      "OmniSearch showing grouped local results across Groups, Favorites, Moments and Saved Articles with the single-row scope strip and zero automatic WeChat requests.",
    viewports: ["desktop", "narrow"],
    setup: searchEverythingWorld,
    target: () => ({ account: ACCOUNT.id }),
    ready: async ({ page, expect }) => {
      await expect(row(page, "Mei Chen")).toBeVisible();
    },
    actions: async ({ page, expect }) => {
      let wechatLookups = 0;
      page.on("request", (request) => {
        const path = new URL(request.url()).pathname;
        if (path.endsWith("/search/contacts") || path.endsWith("/official-accounts/search")) {
          wechatLookups += 1;
        }
      });
      await page.locator(".search-trigger").click();
      const search = page.getByRole("dialog", { name: "Search everything" });
      await expect(search).toBeVisible();
      // Empty query lists Official Accounts only in their own group, never under Friends (including Friends scope).
      await expect(search.getByRole("group", { name: "Official accounts", exact: true })).toContainText("Harbour Hiking Club");
      await expect(search.getByRole("group", { name: "Friends", exact: true })).toContainText("Alex Morgan");
      await expect(search.getByRole("group", { name: "Friends", exact: true })).not.toContainText("Harbour Hiking Club");
      await search.getByRole("button", { name: "Friends", exact: true }).click();
      await expect(search.getByRole("group", { name: "Friends", exact: true })).toContainText("Alex Morgan");
      await expect(search.getByRole("group", { name: "Friends", exact: true })).not.toContainText("Harbour Hiking Club");
      await search.getByRole("button", { name: "All", exact: true }).click();
      await search.getByRole("combobox").fill("weekend");
      await expect(search.getByRole("group", { name: "Groups", exact: true })).toContainText("Weekend trip");
      await expect(search.getByRole("group", { name: "Favorites", exact: true })).toContainText("Weekend Trail Crew");
      await expect(search.getByRole("group", { name: "Moments", exact: true })).toContainText("Bookmarking this weekend trail loop");
      await expect(search.getByRole("group", { name: "Articles", exact: true })).toContainText("Five quiet trails for an autumn weekend");
      // Explicit On WeChat offers both clearly tagged choices without firing on its own.
      const onWechat = search.getByRole("group", { name: "On WeChat", exact: true });
      await expect(onWechat.locator(".omni-kind-tag.is-person")).toHaveText("Person");
      await expect(onWechat.locator(".omni-kind-tag.is-official")).toHaveText("Official account");
      expect(wechatLookups).toBe(0);
    },
  },
  {
    name: "omni-search-on-wechat",
    route: "chats",
    description:
      "Explicit On WeChat lookup showing clearly distinct Person and Official account tags on trigger rows and returned Official Account results below local matches.",
    viewports: ["desktop", "narrow"],
    setup: searchEverythingWorld,
    target: () => ({ account: ACCOUNT.id }),
    ready: async ({ page, expect }) => {
      await expect(row(page, "Mei Chen")).toBeVisible();
    },
    actions: async ({ page, expect }) => {
      let wechatLookups = 0;
      let oaLookups = 0;
      page.on("request", (request) => {
        const path = new URL(request.url()).pathname;
        if (path.endsWith("/search/contacts")) wechatLookups += 1;
        if (path.endsWith("/official-accounts/search")) {
          wechatLookups += 1;
          oaLookups += 1;
        }
      });
      await page.locator(".search-trigger").click();
      const search = page.getByRole("dialog", { name: "Search everything" });
      await expect(search.getByRole("group", { name: "Friends", exact: true })).toContainText("Alex Morgan");
      const input = search.getByRole("combobox");
      await input.fill("harbourweather");
      // Pressing Enter while the new query is debouncing/loading must neither open a stale friend nor call WeChat.
      await input.press("Enter");
      await expect(search).toBeVisible();
      expect(wechatLookups).toBe(0);
      const onWechat = search.getByRole("group", { name: "On WeChat", exact: true });
      await expect(onWechat.locator("[cmdk-item]")).toHaveCount(2);
      expect(oaLookups).toBe(0);
      await onWechat.locator("[cmdk-item]").filter({ hasText: "Find Official Account “harbourweather”" }).click();
      await expect(onWechat.locator("[cmdk-item]").filter({ hasText: "Harbour Weather" })).toBeVisible();
      await expect(input).toBeFocused();
      await expect(search.locator('[cmdk-item][data-selected="true"]')).toHaveAttribute("data-value", "wechat:official_account:found");
      await expect(onWechat.locator(".omni-kind-tag.is-official")).toHaveText("Official account");
      await expect(onWechat.locator(".omni-kind-tag.is-person")).toHaveText("Person");
      expect(oaLookups).toBe(1);
    },
  },
  {
    name: "omni-search-moments-scope",
    route: "chats",
    description: "Moments scope in OmniSearch showing saved post matches and a quiet partial-coverage note without contacting WeChat.",
    viewports: ["desktop", "compact"],
    setup: searchEverythingWorld,
    target: () => ({ account: ACCOUNT.id }),
    ready: async ({ page, expect }) => {
      await expect(row(page, "Mei Chen")).toBeVisible();
    },
    actions: async ({ page, expect }) => {
      await page.locator(".search-trigger").click();
      const search = page.getByRole("dialog", { name: "Search everything" });
      await search.getByRole("button", { name: "Moments", exact: true }).click();
      await search.getByRole("combobox").fill("trail");
      await expect(search.getByRole("group", { name: "Moments", exact: true })).toContainText("Bookmarking this weekend trail loop");
      await expect(search.locator(".omni-section-note")).toContainText("saved post");
      await expect(search.getByRole("button", { name: "Open Moments", exact: true })).toBeVisible();
    },
  },
];
