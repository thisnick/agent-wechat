// Walkthrough recording local search across saved types plus both explicit On WeChat lookups.
import { ACCOUNT } from "../scenes/accounts.mjs";
import { serveArticlePictures } from "../scenes/article-scenes.mjs";
import { searchEverythingWorld } from "../scenes/omni-search-scenes.mjs";
import { row } from "../scenes/shared.mjs";

export default {
  description: "Search locally across groups, favorites, Moments and saved articles, then run explicit On WeChat lookups for an Official Account and a person.",
  viewport: "desktop",
  setup: searchEverythingWorld,
  route: "chats",
  target: () => ({ account: ACCOUNT.id }),
  prepare: async ({ page }) => {
    await serveArticlePictures(page);
    await page.route("**/v1/accounts/*/search/contacts", (route) =>
      route.fulfill({
        json: {
          displayName: "avery.example",
          recipientRef: "journey-person-ref",
          expiresAt: Math.floor(Date.now() / 1000) + 600,
          source: "wechat",
          request: null,
          contactId: null,
        },
      }),
    );
  },
  ready: async ({ page, expect }) => {
    await expect(row(page, "Mei Chen")).toBeVisible();
  },
  run: async ({ page, expect, video }) => {
    await video.chapter("Open Search everything", "Single-row scope bar covering all saved types");
    await page.locator(".search-trigger").click();
    const search = page.getByRole("dialog", { name: "Search everything" });
    await expect(search).toBeVisible();
    await video.pause(700);

    await video.chapter("Local search across saved data", "Matches Groups, Favorites, Moments and Saved Articles without contacting WeChat");
    const input = search.getByRole("combobox");
    await video.type(input, "weekend");
    await expect(search.getByRole("group", { name: "Groups", exact: true })).toContainText("Weekend trip");
    await expect(search.getByRole("group", { name: "Favorites", exact: true })).toContainText("Weekend Trail Crew");
    await expect(search.getByRole("group", { name: "Moments", exact: true })).toContainText("Bookmarking this weekend trail loop");
    await expect(search.getByRole("group", { name: "Articles", exact: true })).toContainText("Five quiet trails for an autumn weekend");
    await video.pause(1200);

    await video.chapter("Open a saved article in place", "Opens the article reader without switching tabs");
    await search.getByRole("group", { name: "Articles", exact: true }).locator("[cmdk-item]").first().click();
    const reader = page.getByRole("dialog", { name: "Five quiet trails for an autumn weekend" });
    await expect(reader).toBeVisible();
    await video.pause(1200);
    await page.keyboard.press("Escape");
    await expect(reader).toHaveCount(0);

    await video.chapter("Explicit On WeChat Official Account lookup", "Separate Person and Official account tags run only when clicked");
    await page.locator(".search-trigger").click();
    await expect(search).toBeVisible();
    await video.type(input, "harbourweather");
    const onWechat = search.getByRole("group", { name: "On WeChat", exact: true });
    await expect(onWechat.locator("[cmdk-item]")).toHaveCount(2);
    await video.pause(900);
    await onWechat.locator("[cmdk-item]").filter({ hasText: "Find Official Account “harbourweather”" }).click();
    await expect(onWechat.locator("[cmdk-item]").filter({ hasText: "Harbour Weather" })).toBeVisible();
    await video.pause(1100);
    await onWechat.locator("[cmdk-item]").filter({ hasText: "Harbour Weather" }).click();
    const preview = page.getByRole("dialog", { name: "Harbour Weather" });
    await expect(preview).toBeVisible();
    await video.pause(1100);
    await page.keyboard.press("Escape");
    await expect(preview).toHaveCount(0);

    await video.chapter("Explicit On WeChat Person lookup", "Looks up a person by exact ID only on explicit action");
    await page.locator(".search-trigger").click();
    await expect(search).toBeVisible();
    await video.type(input, "avery.example");
    await expect(onWechat.locator("[cmdk-item]")).toHaveCount(2);
    await video.pause(800);
    await onWechat.locator("[cmdk-item]").filter({ hasText: "Find person “avery.example”" }).click();
    await expect(onWechat.locator("[cmdk-item]").filter({ hasText: "Add contact" })).toBeVisible();
    await video.pause(1100);
    await onWechat.locator("[cmdk-item]").filter({ hasText: "Add contact" }).click();
    const card = page.getByRole("dialog", { name: "Contact details" });
    await expect(card).toBeVisible();
    await video.pause(1200);
  },
};
