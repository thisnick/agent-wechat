// Visual scenes for expanded OmniSearch across local types (Contacts, Groups, Messages,
// Favorites, Moments, Official Accounts, Articles) and explicit tagged On WeChat lookups.
import { ACCOUNT } from "./accounts.mjs";
import { prepareContactScenes } from "./contact-scene-fixtures.mjs";
import { officialAccountsWorld } from "./official-accounts-scenes.mjs";
import { row, standardWorld } from "./shared.mjs";

/** World with chats, Favorites, cached Moments, and Official Accounts + saved articles. */
export async function searchEverythingWorld(sim) {
  return sim.snapshot("search-everything", async () => {
    const world = await officialAccountsWorld(sim);
    await sim.seedFavorites();
    await sim.advance(60);
    const momentId = await sim.momentPost({
      author: "sim_mei",
      text: "Bookmarking this weekend trail loop for Saturday.",
      location: { name: "Marin Headlands", city: "San Francisco" },
    });
    // Wait for Moments sync to record SnsTopItem_1, cache page 1 in sns.db, and clear
    // the feed unread dot before snapshotting so the Moments nav icon stays deterministic.
    await sim.momentFeedSettled(momentId);
    await sim.client.moments(ACCOUNT.id, { limit: 10, refresh: true });
    await sim.client.markMomentsRead(ACCOUNT.id);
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
      await expect(page.locator(".moments-rail-dot")).toHaveCount(0);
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
      let releaseLocalSearch;
      const localSearchReleased = new Promise((resolve) => {
        releaseLocalSearch = resolve;
      });
      await page.route(/\/v1\/accounts\/[^/]+\/contacts\?/, async (route) => {
        const url = new URL(route.request().url());
        if (url.searchParams.get("query") === "harbourweather" && url.searchParams.get("relation") === "friend") {
          await localSearchReleased;
        }
        await route.fallback().catch(() => {});
      });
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
      try {
        await input.fill("harbourweather");
        // Pressing Enter while the new query is debouncing/loading must neither open a stale friend nor call WeChat.
        await input.press("Enter");
        await expect(search).toBeVisible();
        expect(wechatLookups).toBe(0);
      } finally {
        releaseLocalSearch();
      }
      await expect(search.locator(".omni-local-empty")).toBeVisible();
      const onWechat = search.getByRole("group", { name: "On WeChat", exact: true });
      await expect(onWechat.locator("[cmdk-item]")).toHaveCount(2);
      expect(oaLookups).toBe(0);
      await onWechat.locator("[cmdk-item]").filter({ hasText: "Find Official Account “harbourweather”" }).click();
      await expect(onWechat.locator("[cmdk-item]").filter({ hasText: "Harbour Weather" })).toBeVisible();
      await expect(input).toBeFocused();
      await expect(search.locator('[cmdk-item][data-selected="true"]')).toHaveAttribute("data-value", "wechat:official_account:found");
      await expect(onWechat.locator(".omni-kind-tag.is-official")).toHaveText("Official account");
      await expect(onWechat.locator(".omni-kind-tag.is-person")).toHaveText("Person");
      await expect(page.locator(".moments-rail-dot")).toHaveCount(0);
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
      await expect(page.locator(".moments-rail-dot")).toHaveCount(0);
    },
  },
  {
    name: "omni-search-selection-order",
    route: "contacts",
    description:
      "OmniSearch moves default highlight to row 1 when parallel sources resolve out of order while keeping explicit mouse hover and arrow-key selections locked across late arrivals.",
    viewports: ["desktop"],
    coveredBy: "contact-search-other-people",
    setup: standardWorld,
    target: () => ({ account: ACCOUNT.id }),
    prepare: prepareContactScenes,
    ready: async ({ page, expect }) => {
      await expect(row(page, "Daniel Park")).toBeVisible();
    },
    actions: async ({ page, expect }) => {
      let holdUnknown = false;
      let releaseUnknown = null;
      let wechatPersonCalls = 0;
      const unknown = { id: "sim_mei", username: "sim_mei", displayName: "Mei Chen", relation: "unknown" };
      const nonContact = { id: "sim_outsider", username: "sim_outsider", displayName: "Mei Rivera", relation: "non_contact" };

      await page.route(/\/v1\/accounts\/[^/]+\/contacts(?:\?.*)?$/, async (route) => {
        const url = new URL(route.request().url());
        const relation = url.searchParams.get("relation");
        const query = url.searchParams.get("query") || "";
        if (relation === "unknown") {
          if (query === "Mei" && holdUnknown) {
            await new Promise((resolve) => {
              releaseUnknown = resolve;
            });
          }
          return route.fulfill({ json: { items: query === "Mei" ? [unknown] : [], nextCursor: null } });
        }
        if (relation === "non_contact") {
          return route.fulfill({ json: { items: query === "Mei" ? [nonContact] : [], nextCursor: null } });
        }
        if (relation === "friend" && query === "Mei") {
          return route.fulfill({ json: { items: [], nextCursor: null } });
        }
        await route.fallback();
      });

      await page.route("**/v1/accounts/*/search/contacts", async (route) => {
        wechatPersonCalls += 1;
        await route.fulfill({
          json: {
            displayName: "Mei (On WeChat)",
            recipientRef: "scene-mei-ref",
            expiresAt: 1700001400,
            source: "wechat",
            request: null,
            contactId: null,
          },
        });
      });

      await page.locator(".search-trigger").click();
      const search = page.getByRole("dialog", { name: "Search everything" });
      const input = search.getByRole("combobox");
      const otherPeopleBtn = search.getByRole("button", { name: "Other people", exact: true });
      const friendsBtn = search.getByRole("button", { name: "Friends", exact: true });
      const selectedItem = search.locator('[cmdk-item][data-selected="true"]');
      const meiChen = search.locator('[cmdk-item][data-value="otherPeople:sim_mei"]');
      const meiRivera = search.locator('[cmdk-item][data-value="otherPeople:sim_outsider"]');
      const findPerson = search.locator('[cmdk-item][data-value="wechat:person:find"]');

      // 1. Automatic fallback: non_contact (Mei Rivera) resolves before unknown (Mei Chen);
      // once Mei Chen arrives and sorts into row 1, default highlight must move to Mei Chen.
      await otherPeopleBtn.click();
      holdUnknown = true;
      await input.fill("Mei");
      await expect(meiRivera).toBeVisible();
      await expect(selectedItem).toHaveAttribute("data-value", "otherPeople:sim_outsider");
      holdUnknown = false;
      releaseUnknown?.();
      await expect(meiChen).toBeVisible();
      await expect(selectedItem).toHaveAttribute("data-value", "otherPeople:sim_mei");

      // 2. Settled real mouse hover: hovering row 2 (Mei Rivera) keeps it highlighted and Enter opens it.
      await input.focus();
      const riveraBox = await meiRivera.boundingBox();
      await page.mouse.move(riveraBox.x + riveraBox.width / 2, riveraBox.y + riveraBox.height / 2, { steps: 3 });
      await page.waitForTimeout(150);
      await expect(selectedItem).toHaveAttribute("data-value", "otherPeople:sim_outsider");
      await input.press("Enter");
      const card = page.getByRole("dialog", { name: "Contact details" });
      await expect(card).toContainText("Mei Rivera");
      await card.getByRole("button", { name: "Close", exact: true }).click();
      await expect(card).toHaveCount(0);

      // 3. Real mouse hover before late-arriving source: hover Find person, pause, release Mei Chen, then Enter.
      await friendsBtn.click();
      await expect(meiChen).toHaveCount(0);
      holdUnknown = true;
      releaseUnknown = null;
      await otherPeopleBtn.click();
      await input.focus();
      await expect(meiRivera).toBeVisible();
      await expect(findPerson).toBeVisible();
      const findBox = await findPerson.boundingBox();
      await page.mouse.move(findBox.x + findBox.width / 2, findBox.y + findBox.height / 2, { steps: 3 });
      await page.waitForTimeout(150);
      await expect(selectedItem).toHaveAttribute("data-value", "wechat:person:find");
      holdUnknown = false;
      releaseUnknown?.();
      await expect(meiChen).toBeVisible();
      await page.waitForTimeout(150);
      await expect(selectedItem).toHaveAttribute("data-value", "wechat:person:find");
      await input.press("Enter");
      await expect.poll(() => wechatPersonCalls).toBe(1);
      await expect(search.locator('[cmdk-item][data-value="wechat:person:found"]')).toBeVisible();
      await expect(selectedItem).toHaveAttribute("data-value", "wechat:person:found");
      await expect(card).toHaveCount(0);

      // 4. Arrow-key selection before late-arriving source: ArrowDown locks row 2 across Mei Chen's arrival.
      await page.mouse.move(0, 0);
      await friendsBtn.click();
      await expect(meiChen).toHaveCount(0);
      holdUnknown = true;
      releaseUnknown = null;
      await otherPeopleBtn.click();
      await input.focus();
      await expect(meiRivera).toBeVisible();
      await expect(selectedItem).toHaveAttribute("data-value", "otherPeople:sim_outsider");
      await input.press("ArrowDown");
      await expect(selectedItem).toHaveAttribute("data-value", "wechat:person:found");
      holdUnknown = false;
      releaseUnknown?.();
      await expect(meiChen).toBeVisible();
      await page.waitForTimeout(150);
      await expect(selectedItem).toHaveAttribute("data-value", "wechat:person:found");
      await input.press("ArrowUp");
      await expect(selectedItem).toHaveAttribute("data-value", "otherPeople:sim_outsider");
      await input.press("Enter");
      await expect(card).toContainText("Mei Rivera");
      await card.getByRole("button", { name: "Close", exact: true }).click();
      await expect(card).toHaveCount(0);
    },
  },
];
