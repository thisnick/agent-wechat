// Reading an Official Account article inside the app: the card's Read action, the wait
// while the hub fetches the page, the article, and closing it.
import { ACCOUNT } from "../scenes/accounts.mjs";
import { ARTICLE_TITLE, articleWorld, serveArticlePictures } from "../scenes/article-scenes.mjs";

export default {
  description: "An Official Account article shared in a chat is read inside the app, scrolled to its end and closed.",
  viewport: "desktop",
  setup: articleWorld,
  route: "chat",
  target: (world) => ({ account: ACCOUNT.id, thread: world.mei }),
  prepare: async ({ page }) => {
    await serveArticlePictures(page);
    // A live read takes a few seconds while the hub fetches the page; the simulator answers
    // at once, so hold its answer long enough to show the wait.
    await page.route(/\/messages\/[^/]+\/article$/, async (route) => {
      await new Promise((resolve) => setTimeout(resolve, 2500));
      await route.continue();
    });
  },
  ready: async ({ page, expect }) => {
    await expect(page.getByRole("button", { name: `Read ${ARTICLE_TITLE} here` })).toBeVisible();
  },
  run: async ({ page, expect, video }) => {
    await video.chapter("An article link", "Official Account articles get a Read action under their card");
    await video.caption("The card still opens the link outside; Read opens the article here");
    await video.pause(1800);

    await page.getByRole("button", { name: `Read ${ARTICLE_TITLE} here` }).click();
    const reader = page.getByRole("dialog", { name: ARTICLE_TITLE });
    await video.caption("The hub fetches the page and returns it as Markdown");
    await expect(reader.getByRole("status")).toContainText("Loading article");
    await expect(reader.getByRole("heading", { name: ARTICLE_TITLE })).toBeVisible();
    await expect(reader.getByRole("img", { name: "Morning light on the ridge path" })).toHaveJSProperty("complete", true);
    await video.caption("Title, account, author and publish time, then the article");
    await video.pause(2200);

    await video.caption("Lists, tables, quotes and code are drawn from the Markdown");
    const scroller = reader.locator(".article-scroll");
    await scroller.hover();
    for (let step = 0; step < 14; step++) {
      await page.mouse.wheel(0, 130);
      await video.pause(260);
    }
    await expect(reader.getByText("Send your own route notes")).toBeVisible();
    await video.caption("A picture that doesn't load leaves a link to it");
    await video.pause(2200);

    await video.caption(null);
    await reader.getByRole("button", { name: "Close" }).click();
    await expect(reader).toBeHidden();
    await video.pause(1200);
  },
};
