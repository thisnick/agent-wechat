import { ACCOUNT } from "../scenes/accounts.mjs";
import { serveArticlePictures } from "../scenes/article-scenes.mjs";
import { officialAccountsWorld } from "../scenes/official-accounts-scenes.mjs";

const SECOND_TITLE = "Packing for ridge fog";

export default {
  description: "Browsing followed Official Accounts, refreshing a profile, reading a secondary article from a multi-article push, and opening its chat.",
  viewport: "desktop",
  route: "official-accounts",
  setup: officialAccountsWorld,
  prepare: ({ page }) => serveArticlePictures(page),
  target: () => ({ account: ACCOUNT.id }),
  ready: async ({ page, expect }) => {
    await expect(page.getByRole("heading", { name: "Official Accounts", exact: true })).toBeVisible();
    await expect(page.getByRole("heading", { name: SECOND_TITLE })).toBeVisible();
  },
  run: async ({ page, expect, video }) => {
    await video.chapter("Official Accounts", "Browse followed accounts and their combined article feed");
    await video.pause(900);

    await video.caption("Select an Official Account to inspect its profile and articles");
    await page
      .getByRole("button", { name: /Harbour Hiking Club/ })
      .first()
      .click();
    await expect(page.getByRole("button", { name: "Refresh profile" })).toBeVisible();
    await video.pause(800);

    await video.caption("Refresh profile attributes from WeChat");
    await page.getByRole("button", { name: "Refresh profile" }).click();
    await expect(page.getByText("Profile updated from WeChat.")).toBeVisible();
    await video.pause(900);

    await video.caption("Read the second article of a multi-article push in the built-in reader");
    await page.getByRole("button", { name: `Read ${SECOND_TITLE} here` }).click();
    const dialog = page.getByRole("dialog", { name: SECOND_TITLE });
    await expect(dialog.getByRole("heading", { name: SECOND_TITLE })).toBeVisible();
    await expect(dialog.getByText("Essential checklist")).toBeVisible();
    await video.pause(1200);

    await dialog.getByRole("button", { name: "Close" }).click();
    await expect(dialog).toBeHidden();
    await video.pause(400);

    await video.caption("Open the Official Account chat to see the multi-article push card");
    await page.getByRole("button", { name: "Open chat" }).click();
    await expect(page.getByRole("button", { name: `Read ${SECOND_TITLE} here` })).toBeVisible();
    await video.pause(1100);
    await video.caption(null);
  },
};
