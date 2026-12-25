// Official Account article links: the card with its Read action, and the reader it opens.
// The simulator serves a synthetic article page, which the hub converts to Markdown as it
// does a real one. The article's pictures name a reserved host: the first is supplied
// here, and the second is left unreachable to show what replaces a picture that won't load.
import { PNG } from "pngjs";
import { ACCOUNT } from "./accounts.mjs";
import { standardWorld } from "./shared.mjs";

export const ARTICLE_TITLE = "Five quiet trails for an autumn weekend";
const REMOVED_TITLE = "Summer timetable changes";
const RIDGE_PICTURE = "https://pictures.simulator.invalid/article/ridge.png";

/** A drawn landscape (sky, sun, two ridges), so the scenes need no photograph. */
function ridgePicture() {
  const png = new PNG({ width: 960, height: 420 });
  for (let y = 0; y < png.height; y++) {
    for (let x = 0; x < png.width; x++) {
      const far = 250 + 34 * Math.sin(x / 95) + 14 * Math.sin(x / 31);
      const near = 320 + 42 * Math.sin(x / 140 + 2) + 10 * Math.sin(x / 23);
      const sun = Math.hypot(x - 700, y - 120) < 46;
      const sky = [246 - y * 0.12, 214 - y * 0.05, 170 + y * 0.12];
      const [red, green, blue] = y > near ? [58, 84, 74] : y > far ? [104, 132, 118] : sun ? [255, 244, 214] : sky;
      png.data.set([red, green, blue, 255], (y * png.width + x) * 4);
    }
  }
  return PNG.sync.write(png);
}

/** Answers the article's first picture; every other outside address stays unreachable. */
export async function serveArticlePictures(page) {
  const body = ridgePicture();
  await page.route(RIDGE_PICTURE, (route) => route.fulfill({ body, contentType: "image/png" }));
}

/** The standard chats, then a link to another site and two article links from Mei. */
export async function articleWorld(sim) {
  const world = await standardWorld(sim);
  for (const kind of ["web_link", "article_link_removed", "article_link"]) {
    await sim.advance(30);
    await sim.media(world.mei, kind);
  }
  const messages = await sim.settled(world.mei, 8);
  if (messages.filter((message) => message.link).length !== 3) throw new Error("The link cards have no link");
  return world;
}

const target = (world) => ({ account: ACCOUNT.id, thread: world.mei });
const readButton = (page, title) => page.getByRole("button", { name: `Read ${title} here` });

const ready = async ({ page, expect }) => {
  await expect(readButton(page, ARTICLE_TITLE)).toBeVisible();
  await expect(readButton(page, REMOVED_TITLE)).toBeVisible();
};

/** Opens the reader on the article and waits for its first picture. */
export async function openArticle(page, expect) {
  await readButton(page, ARTICLE_TITLE).click();
  const reader = page.getByRole("dialog", { name: ARTICLE_TITLE });
  await expect(reader.getByRole("heading", { name: ARTICLE_TITLE })).toBeVisible();
  await expect(reader.getByRole("img", { name: "Morning light on the ridge path" })).toHaveJSProperty("complete", true);
  return reader;
}

export const articleScenes = [
  {
    name: "article-link-card",
    route: "chat",
    description: "Shared links in a chat: two Official Account articles, each with a Read action under its card, and a link to another site without one.",
    viewports: ["desktop", "narrow"],
    setup: articleWorld,
    target,
    ready: async ({ page, expect }) => {
      await ready({ page, expect });
      await expect(page.getByRole("link", { name: /^Open Trail conditions this week/ })).toBeVisible();
      await expect(page.getByRole("button", { name: /^Read / })).toHaveCount(2);
    },
  },
  {
    name: "article-reader",
    route: "chat",
    description:
      "An article opened from its card: the account in the bar with Open original, then the title, author, publish time, a picture, text, a list and a table.",
    viewports: ["desktop", "narrow"],
    setup: articleWorld,
    prepare: ({ page }) => serveArticlePictures(page),
    target,
    ready,
    actions: async ({ page, expect }) => {
      const reader = await openArticle(page, expect);
      await expect(reader.getByText("Harbour Hiking Club").first()).toBeVisible();
      await expect(reader.getByText("Lin Wei", { exact: true })).toBeVisible();
      await expect(reader.getByRole("link", { name: "Open original" })).toHaveAttribute("href", "http://mp.weixin.qq.com/s/simulator-article");
      await expect(reader.getByRole("link", { name: "list of trail conditions" })).toHaveAttribute("target", "_blank");
      await expect(reader.getByRole("table")).toBeAttached();
      // Nothing from the page's scripts reaches the reader.
      await expect(reader.getByText("never shown")).toHaveCount(0);
    },
  },
  {
    name: "article-reader-end",
    route: "chat",
    description: "The end of the same article: a numbered list, a quote, a picture that did not load shown as a link to it, a code block and a rule.",
    viewports: ["desktop", "narrow"],
    setup: articleWorld,
    prepare: ({ page }) => serveArticlePictures(page),
    target,
    ready,
    actions: async ({ page, expect }) => {
      const reader = await openArticle(page, expect);
      await reader.locator(".article-scroll").evaluate((scroller) => scroller.scrollTo(0, scroller.scrollHeight));
      const missing = reader.getByRole("link", { name: /The reservoir from the second summit/ });
      await expect(missing).toBeVisible();
      await expect(missing).toHaveAttribute("href", "https://pictures.simulator.invalid/article/reservoir.png");
      await expect(reader.getByText("def finish_time(distance_km, pace=22):")).toBeVisible();
      await expect(reader.getByText("Send your own route notes")).toBeVisible();
    },
  },
  {
    name: "article-reader-unavailable",
    route: "chat",
    description: "The reader for an article whose page no longer has a body: the card's title, why it can't be read, Try again and Open original.",
    viewports: ["desktop", "narrow"],
    setup: articleWorld,
    target,
    ready,
    actions: async ({ page, expect }) => {
      await readButton(page, REMOVED_TITLE).click();
      const reader = page.getByRole("dialog", { name: REMOVED_TITLE });
      await expect(reader.getByRole("alert")).toContainText("This article can’t be read here.");
      await expect(reader.getByRole("button", { name: "Try again" })).toBeVisible();
      await expect(reader.getByRole("link", { name: "Open original" })).toBeVisible();
    },
  },
  {
    name: "article-reader-blocked",
    route: "chat",
    description:
      "The reader for a blocked Official Account article: explains WeChat blocked reading it here and promotes Open original without a futile Try again button.",
    viewports: ["desktop", "narrow"],
    setup: articleWorld,
    prepare: async ({ page }) => {
      await page.route("**/v1/accounts/*/messages/*/article", (route) =>
        route.fulfill({
          status: 502,
          contentType: "application/json",
          body: JSON.stringify({ error: { code: "article_blocked", retryable: false } }),
        }),
      );
    },
    target,
    ready,
    actions: async ({ page, expect }) => {
      await readButton(page, REMOVED_TITLE).click();
      const reader = page.getByRole("dialog", { name: REMOVED_TITLE });
      await expect(reader.getByRole("alert")).toContainText("WeChat blocked this article from being read here.");
      await expect(reader.getByRole("link", { name: "Open original" })).toHaveAttribute("href", "http://mp.weixin.qq.com/s/simulator-removed");
      await expect(reader.getByRole("button", { name: "Try again" })).toHaveCount(0);
    },
  },
  {
    name: "article-reader-media-only",
    route: "chat",
    description: "The reader for a media-only Official Account article: notice to open the original page and a structured list of declared media items.",
    viewports: ["desktop", "narrow"],
    setup: articleWorld,
    prepare: async ({ page }) => {
      await page.route("**/v1/accounts/*/messages/*/article", (route) =>
        route.fulfill({
          status: 200,
          contentType: "application/json",
          body: JSON.stringify({
            url: "http://mp.weixin.qq.com/s/simulator-article",
            title: ARTICLE_TITLE,
            accountName: "Harbour Hiking Club",
            publishedAt: "2026-01-01T00:00:00+00:00",
            markdown: "",
            media: [
              { kind: "video", sourceKind: "player", url: "https://v.example.invalid/player?vid=demo", title: "Ridge trail walk", mediaId: "demo" },
              { kind: "audio", sourceKind: "reference", title: "Trail audio notes", durationSeconds: 65, mediaId: "voice_1" },
            ],
          }),
        }),
      );
    },
    target,
    ready,
    actions: async ({ page, expect }) => {
      await readButton(page, ARTICLE_TITLE).click();
      const reader = page.getByRole("dialog", { name: ARTICLE_TITLE });
      await expect(reader.getByText("This article contains only embedded media.")).toBeVisible();
      await expect(reader.getByRole("link", { name: "Video: Ridge trail walk" })).toHaveAttribute("href", "https://v.example.invalid/player?vid=demo");
      await expect(reader.getByText("Audio: Trail audio notes")).toBeVisible();
    },
  },
];
