// Walkthrough of the unified sidebar search bar across Messages, Contacts, Favorites, and Official Accounts.
import { ACCOUNT } from "../scenes/accounts.mjs";
import { officialAccountsWorld } from "../scenes/official-accounts-scenes.mjs";
import { row } from "../scenes/shared.mjs";

async function allFourTabsWorld(sim) {
  const world = await officialAccountsWorld(sim);
  await sim.seedFavorites();
  return world;
}

export default {
  description: "The sidebar search bar opens OmniSearch with the matching scope on Messages, Contacts, Favorites, and Official Accounts.",
  viewport: "desktop",
  setup: allFourTabsWorld,
  route: "chats",
  target: () => ({ account: ACCOUNT.id }),
  ready: async ({ page, expect }) => {
    await expect(row(page, "Mei Chen")).toBeVisible();
    await expect(page.locator(".search-trigger")).toBeVisible();
  },
  run: async ({ page, expect, video }) => {
    const nav = page.getByRole("navigation", { name: "Main navigation" });
    const search = page.getByRole("dialog", { name: "Search everything" });
    const trigger = page.locator(".search-trigger");

    await video.chapter("Unified sidebar search", "Messages, Contacts, Favorites, and Official Accounts share one search trigger");

    // 1. Messages -> All scope
    await video.caption("Messages: opens OmniSearch on All", { position: "bottom" });
    await trigger.click();
    await expect(search).toBeVisible();
    await expect(search.getByRole("button", { name: "All", exact: true })).toHaveAttribute("aria-pressed", "true");
    await video.pause(1100);
    await page.keyboard.press("Escape");
    await expect(search).toHaveCount(0);

    // 2. Contacts -> Friends scope
    await video.caption("Contacts: opens OmniSearch on Friends", { position: "bottom" });
    await nav.getByRole("button", { name: "Contacts", exact: true }).click();
    await expect(page.getByRole("heading", { name: "Contacts", exact: true })).toBeVisible();
    await trigger.click();
    await expect(search).toBeVisible();
    await expect(search.getByRole("button", { name: "Friends", exact: true })).toHaveAttribute("aria-pressed", "true");
    await video.pause(1100);
    await page.keyboard.press("Escape");
    await expect(search).toHaveCount(0);

    // 3. Favorites -> Favorites scope (search & open an untitled note in place)
    await video.caption("Favorites: opens OmniSearch on Favorites and opens a match in place", { position: "bottom" });
    await nav.getByRole("button", { name: "Favorites", exact: true }).click();
    await expect(page.getByRole("heading", { name: "Favorites", exact: true })).toBeVisible();
    await expect(page.getByText("128 MB of 2 GB")).toBeVisible();
    await trigger.click();
    await expect(search).toBeVisible();
    await expect(search.getByRole("button", { name: "Favorites", exact: true })).toHaveAttribute("aria-pressed", "true");
    await video.type(search.getByRole("combobox"), "Kyoto");
    const noteHit = search.locator("[cmdk-item]").filter({ hasText: "Kyoto autumn checklist" });
    await expect(noteHit).toBeVisible();
    await video.pause(900);
    await noteHit.click();
    await expect(search).toHaveCount(0);
    await expect(page.locator(".fav-detail-card").getByRole("heading", { name: "Kyoto autumn checklist" })).toBeVisible();
    await video.pause(900);

    // 4. Official Accounts -> Official accounts scope (search & open an account in place)
    await video.caption("Official Accounts: opens OmniSearch on Official accounts", { position: "bottom" });
    await nav.getByRole("button", { name: "Official", exact: true }).click();
    await expect(page.getByRole("heading", { name: "Official Accounts", exact: true })).toBeVisible();
    await expect(page.getByRole("button", { name: /Harbour Hiking Club/ }).first()).toBeVisible();
    await trigger.click();
    await expect(search).toBeVisible();
    await expect(search.getByRole("button", { name: "Official accounts", exact: true })).toHaveAttribute("aria-pressed", "true");
    await video.type(search.getByRole("combobox"), "Harbour");
    const oaHit = search.locator("[cmdk-item]").filter({ hasText: "Harbour Hiking Club" });
    await expect(oaHit).toBeVisible();
    await video.pause(900);
    await oaHit.click();
    await expect(search).toHaveCount(0);
    await expect(page.getByRole("heading", { name: "Harbour Hiking Club" }).first()).toBeVisible();
    await video.caption(null);
    await video.pause(1200);
  },
};
