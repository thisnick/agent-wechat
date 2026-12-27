// Official Accounts tab, per-account profile + articles view, multi-article push card,
// template notification card, and reading a secondary article (--item 1) from a push.
import { ACCOUNT } from "./accounts.mjs";
import { serveArticlePictures } from "./article-scenes.mjs";
import { standardWorld } from "./shared.mjs";

const HARBOUR_ID = "gh_sim_harbour";
const TRANSIT_ID = "gh_sim_transit";
const COVER_TITLE = "Five quiet trails for an autumn weekend";
const SECOND_TITLE = "Packing for ridge fog";
const TEMPLATE_TITLE = "Ferry timetable update";

/** Standard chats plus two followed Official Accounts, a 2-article push, and a template card. */
export async function officialAccountsWorld(sim) {
  const world = await standardWorld(sim);
  await sim.seedOfficialAccounts();
  await sim.client.sync(ACCOUNT.id);
  const deadline = Date.now() + 30_000;
  for (;;) {
    const list = await sim.client.officialAccounts(ACCOUNT.id);
    const feed = await sim.client.officialAccountsFeed(ACCOUNT.id);
    if (list.items.length >= 2 && feed.items.length >= 1) break;
    if (Date.now() > deadline) throw new Error("Timed out waiting for seeded Official Accounts to project");
    await new Promise((done) => setTimeout(done, 100));
  }
  await sim.warmAvatars([HARBOUR_ID, TRANSIT_ID], ["HH", "HT"]);
  return { ...world, harbourId: HARBOUR_ID, transitId: TRANSIT_ID };
}

export const officialAccountsScenes = [
  {
    name: "official-accounts-feed",
    route: "official-accounts",
    description: "Official Accounts tab showing followed accounts in the sidebar and the combined article feed with multi-article pushes.",
    viewports: ["desktop", "narrow"],
    setup: officialAccountsWorld,
    target: () => ({ account: ACCOUNT.id }),
    ready: async ({ page, expect }) => {
      await expect(page.getByRole("heading", { name: "Official Accounts", exact: true })).toBeVisible();
      await expect(page.getByRole("button", { name: /Harbour Hiking Club/ }).first()).toBeVisible();
      if ((page.viewportSize()?.width ?? 1280) > 720) {
        await expect(page.getByRole("heading", { name: COVER_TITLE })).toBeVisible();
        await expect(page.getByRole("heading", { name: SECOND_TITLE })).toBeVisible();
      }
    },
    actions: async ({ page, expect }) => {
      if ((page.viewportSize()?.width ?? 1280) <= 720) {
        await page.getByRole("button", { name: /All articles/ }).click();
        await expect(page.getByRole("heading", { name: COVER_TITLE })).toBeVisible();
        await expect(page.getByRole("heading", { name: SECOND_TITLE })).toBeVisible();
      }
    },
  },
  {
    name: "official-account-detail",
    route: "official-account",
    description: "One followed Official Account view showing its verified profile, menu count, Refresh profile action, Open chat action, and saved articles.",
    viewports: ["desktop", "narrow"],
    setup: officialAccountsWorld,
    target: (world) => ({ account: ACCOUNT.id, officialAccount: world.harbourId }),
    ready: async ({ page, expect }) => {
      await expect(page.getByRole("heading", { name: "Harbour Hiking Club" }).first()).toBeVisible();
      await expect(page.getByRole("button", { name: "Refresh profile" })).toBeVisible();
      await expect(page.getByRole("button", { name: "Open chat" })).toBeVisible();
      await expect(page.getByRole("heading", { name: SECOND_TITLE })).toBeVisible();
    },
  },
  {
    name: "official-account-chat-cards",
    route: "chat",
    description: "Official Account chat showing a multi-article push card with Read actions for every article item.",
    viewports: ["desktop"],
    setup: officialAccountsWorld,
    target: (world) => ({ account: ACCOUNT.id, thread: world.harbourId }),
    ready: async ({ page, expect }) => {
      await expect(page.getByRole("button", { name: `Read ${COVER_TITLE} here` })).toBeVisible();
      await expect(page.getByRole("button", { name: `Read ${SECOND_TITLE} here` })).toBeVisible();
    },
  },
  {
    name: "official-account-template-card",
    route: "chat",
    description: "Service Account chat showing a structured template notification card with ordered label and value fields.",
    viewports: ["desktop"],
    setup: officialAccountsWorld,
    target: (world) => ({ account: ACCOUNT.id, thread: world.transitId }),
    ready: async ({ page, expect }) => {
      await expect(page.getByText(TEMPLATE_TITLE).first()).toBeVisible();
      await expect(page.getByText("Central to North Pier")).toBeVisible();
      await expect(page.getByText("On schedule")).toBeVisible();
    },
  },
  {
    name: "official-account-secondary-article",
    route: "official-account",
    description: "Article reader dialog opened on the second item of a multi-article Official Account push.",
    viewports: ["desktop"],
    setup: officialAccountsWorld,
    prepare: ({ page }) => serveArticlePictures(page),
    target: (world) => ({ account: ACCOUNT.id, officialAccount: world.harbourId }),
    ready: async ({ page, expect }) => {
      await expect(page.getByRole("button", { name: `Read ${SECOND_TITLE} here` })).toBeVisible();
    },
    actions: async ({ page, expect }) => {
      await page.getByRole("button", { name: `Read ${SECOND_TITLE} here` }).click();
      const dialog = page.getByRole("dialog", { name: SECOND_TITLE });
      await expect(dialog.getByRole("heading", { name: SECOND_TITLE })).toBeVisible();
      await expect(dialog.getByText("Chen Mei", { exact: true })).toBeVisible();
      await expect(dialog.getByText("Essential checklist")).toBeVisible();
    },
  },
  {
    name: "official-account-follow-dialog",
    route: "official-accounts",
    description: "Follow Official Account dialog showing a verified search match ready to follow.",
    viewports: ["desktop"],
    setup: officialAccountsWorld,
    target: () => ({ account: ACCOUNT.id }),
    ready: async ({ page, expect }) => {
      await expect(page.getByRole("button", { name: "Follow Official Account" })).toBeVisible();
    },
    actions: async ({ page, expect }) => {
      await page.getByRole("button", { name: "Follow Official Account" }).click();
      const dialog = page.getByRole("dialog", { name: "Follow Official Account" });
      await expect(dialog).toBeVisible();
      await dialog.getByRole("textbox", { name: "Exact WeChat ID or gh_ ID" }).fill("harbourweather");
      await dialog.getByRole("button", { name: "Look up" }).click();
      await expect(dialog.getByRole("heading", { name: "Harbour Weather" })).toBeVisible();
      await expect(dialog.getByRole("button", { name: "Follow", exact: true })).toBeVisible();
    },
  },
  {
    name: "official-accounts-older-hub",
    route: "official-accounts",
    description:
      "Official Accounts screen connected to an older hub without Official Accounts routes, showing one update notice without error cards or an empty list.",
    viewports: ["desktop", "narrow"],
    setup: standardWorld,
    prepare: async ({ page }) => {
      await page.route(/\/v1\/accounts\/[^/]+\/official-accounts(?:\/feed)?(?:\?.*)?$/, (route) =>
        route.fulfill({ status: 404, contentType: "text/plain", body: "" }),
      );
    },
    target: () => ({ account: ACCOUNT.id }),
    ready: async ({ page, expect }) => {
      await expect(page.getByRole("heading", { name: "Official Accounts", exact: true })).toBeVisible();
      const notice = page.locator(".notice:visible");
      await expect(notice).toHaveCount(1);
      await expect(notice).toContainText("Official Accounts need a newer agent-wechat hub");
      await expect(notice).toContainText("Update the hub to 4.17.0 or later.");
      await expect(page.getByRole("alert")).toHaveCount(0);
      await expect(page.getByRole("button", { name: "Try again" })).toHaveCount(0);
      await expect(page.locator(".oa-sidebar .search-trigger")).toHaveCount(0);
      await expect(page.locator(".oa-sidebar .filter-chip")).toHaveCount(0);
      await expect(page.getByText("0 accounts")).toHaveCount(0);
      await expect(page.getByText("No followed Official Accounts saved yet.")).toHaveCount(0);
    },
  },
];
