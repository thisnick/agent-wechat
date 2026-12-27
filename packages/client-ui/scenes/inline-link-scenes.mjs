// Inline clickable web addresses in chat bubbles: light and dark contrast across both
// bubble colours, desktop and narrow phone viewports, wrapping, and interaction safety.
import { ACCOUNT } from "./accounts.mjs";
import { standardWorld } from "./shared.mjs";

const LONG_URL = "https://example.com/archive/2026/autumn/weekend-itinerary/very-long-segment-name-for-wrapping-check?ref=station&day=saturday";
const INCOMING_MIXED = "See https://en.wikipedia.org/wiki/WeChat_(app) and www.example.org/guide! Plain example.com and notes.txt stay text.";
const OUTGOING_CJK = "看看https://example.com/trail地图，还有（www.example.org/pack）。[Smile]";
const INCOMING_LONG = `Full schedule: ${LONG_URL}`;
const INCOMING_WHOLE = "https://zh.wikipedia.org/wiki/微信";
const OUTGOING_REPLY = "Updated notes at https://example.com/notes/saturday";

async function seedInlineLinks(sim) {
  const world = await standardWorld(sim);
  const before = await sim.messages(world.mei);
  await sim.advance(30);
  await sim.inbound(world.mei, INCOMING_MIXED);
  await sim.settled(world.mei, before.length + 1);
  const afterFirst = await sim.messages(world.mei);
  const mixed = afterFirst.find((m) => m.body === INCOMING_MIXED);
  if (!mixed?.serverId) throw new Error("Failed to locate seeded inline-link incoming message");

  await sim.advance(25);
  await sim.inbound(world.mei, OUTGOING_CJK, { self: true });
  await sim.advance(25);
  await sim.inbound(world.mei, INCOMING_LONG);
  await sim.advance(25);
  await sim.inbound(world.mei, INCOMING_WHOLE);
  await sim.advance(25);
  await sim.inbound(world.mei, OUTGOING_REPLY, { self: true, replyTo: mixed.serverId });
  const settled = await sim.settled(world.mei, before.length + 5);

  const cjk = settled.find((m) => m.body === OUTGOING_CJK);
  const longMsg = settled.find((m) => m.body === INCOMING_LONG);
  const wholeMsg = settled.find((m) => m.body === INCOMING_WHOLE);
  const reply = settled.find((m) => m.body === OUTGOING_REPLY);
  if (!cjk || !longMsg || !wholeMsg || !reply) throw new Error("Failed to locate seeded inline-link messages");

  return {
    ...world,
    mixedId: mixed.id,
    cjkId: cjk.id,
    longId: longMsg.id,
    wholeId: wholeMsg.id,
    replyId: reply.id,
  };
}

function inlineLinksWorld(sim) {
  return sim.snapshot("inline-links", seedInlineLinks);
}

async function assertInlineLinksRendered(page, expect, world) {
  const mixedArticle = page.locator(`article[data-message-id="${world.mixedId}"]`);
  const cjkArticle = page.locator(`article[data-message-id="${world.cjkId}"]`);
  const longArticle = page.locator(`article[data-message-id="${world.longId}"]`);
  const replyArticle = page.locator(`article[data-message-id="${world.replyId}"]`);

  await expect(replyArticle).toBeVisible();

  const mixedLinks = mixedArticle.locator("a.message-inline-link");
  await expect(mixedLinks).toHaveCount(2);
  await expect(mixedLinks.nth(0)).toHaveText("https://en.wikipedia.org/wiki/WeChat_(app)");
  await expect(mixedLinks.nth(0)).toHaveAttribute("href", "https://en.wikipedia.org/wiki/WeChat_(app)");
  await expect(mixedLinks.nth(0)).toHaveAttribute("target", "_blank");
  await expect(mixedLinks.nth(0)).toHaveAttribute("rel", "noopener noreferrer");
  await expect(mixedLinks.nth(1)).toHaveText("www.example.org/guide");
  await expect(mixedLinks.nth(1)).toHaveAttribute("href", "https://www.example.org/guide");

  const cjkLinks = cjkArticle.locator("a.message-inline-link");
  await expect(cjkLinks).toHaveCount(2);
  await expect(cjkLinks.nth(0)).toHaveText("https://example.com/trail");
  await expect(cjkLinks.nth(0)).toHaveAttribute("href", "https://example.com/trail");
  await expect(cjkLinks.nth(1)).toHaveText("www.example.org/pack");
  await expect(cjkLinks.nth(1)).toHaveAttribute("href", "https://www.example.org/pack");

  const longLink = longArticle.locator("a.message-inline-link");
  await expect(longLink).toHaveCount(1);
  await expect(longLink).toHaveText(LONG_URL);
  const fitsBubble = await longArticle.evaluate((el) => {
    const bubble = el.querySelector(".bubble");
    const link = el.querySelector("a.message-inline-link");
    if (!bubble || !link) return false;
    const br = bubble.getBoundingClientRect();
    const lr = link.getBoundingClientRect();
    return lr.right <= br.right + 1 && bubble.scrollWidth <= bubble.clientWidth + 1;
  });
  expect(fitsBubble, "long URL wraps within its bubble without horizontal overflow").toBe(true);

  // An address that is the whole message keeps its Chinese path.
  const wholeLink = page.locator(`article[data-message-id="${world.wholeId}"] a.message-inline-link`);
  await expect(wholeLink).toHaveText(INCOMING_WHOLE);
  await expect(wholeLink).toHaveAttribute("href", "https://zh.wikipedia.org/wiki/%E5%BE%AE%E4%BF%A1");

  // Reply body links its own URL while its quoted preview keeps URLs as plain text.
  await expect(replyArticle.locator(".quote-preview a")).toHaveCount(0);
  const replyLinks = replyArticle.locator("a.message-inline-link");
  await expect(replyLinks).toHaveCount(1);
  await expect(replyLinks.nth(0)).toHaveText("https://example.com/notes/saturday");
  await expect(replyLinks.nth(0)).toHaveAttribute("href", "https://example.com/notes/saturday");
}

export const inlineLinkScenes = [
  {
    name: "chat-inline-links",
    route: "chat",
    description:
      "Incoming and outgoing messages with inline web links, Chinese punctuation boundaries, balanced parentheses, a wrapping long address, an address with a Chinese path, and a quoted reply whose preview stays plain text.",
    viewports: ["desktop", "narrow"],
    setup: inlineLinksWorld,
    target: (world) => ({ account: ACCOUNT.id, thread: world.mei }),
    ready: ({ page, expect, world }) => assertInlineLinksRendered(page, expect, world),
  },
  {
    name: "chat-inline-links-dark",
    route: "chat",
    description: "Dark-theme conversation showing inline web link contrast in both incoming and outgoing bubbles on desktop and phone.",
    viewports: ["desktop", "narrow"],
    setup: inlineLinksWorld,
    target: (world) => ({ account: ACCOUNT.id, thread: world.mei }),
    prepare: async ({ page }) => {
      await page.addInitScript(() => {
        try {
          localStorage.setItem("agentwechat-theme", "dark");
        } catch {}
      });
    },
    ready: async ({ page, expect, world }) => {
      await assertInlineLinksRendered(page, expect, world);
      await expect.poll(() => page.evaluate(() => document.body.classList.contains("dark"))).toBe(true);
    },
  },
  {
    name: "chat-inline-links-interactions",
    coveredBy: "chat-inline-links",
    route: "chat",
    description:
      "Verifies clicking an inline link bubbles to document without toggling message selection or opening a context menu and partial quoting works across links and emoji.",
    viewports: ["desktop"],
    setup: inlineLinksWorld,
    target: (world) => ({ account: ACCOUNT.id, thread: world.mei }),
    ready: ({ page, expect, world }) => assertInlineLinksRendered(page, expect, world),
    actions: async ({ page, expect, world }) => {
      const cjkArticle = page.locator(`article[data-message-id="${world.cjkId}"]`);
      const trailLink = cjkArticle.locator("a.message-inline-link").first();

      // Keyboard focus reaches inline links directly.
      await trailLink.focus();
      await expect(trailLink).toBeFocused();

      // Right-clicking an inline link does not open the avatar context menu.
      await trailLink.click({ button: "right" });
      await expect(page.locator(".avatar-menu")).toHaveCount(0);

      // Selecting across a link and trailing emoji resolves partial-quote source offsets accurately.
      await page.evaluate((messageId) => {
        const el = document.querySelector(`[data-partial-quote-message-id="${CSS.escape(messageId)}"]`);
        if (!el) throw new Error(`Missing partial-quote container for ${messageId}`);
        const walker = document.createTreeWalker(el, NodeFilter.SHOW_TEXT);
        const nodes = [];
        let full = "";
        while (walker.nextNode()) {
          const node = walker.currentNode;
          nodes.push({ node, start: full.length, end: full.length + node.nodeValue.length });
          full += node.nodeValue;
        }
        const needle = "www.example.org/pack）。🙂";
        const matchIdx = full.indexOf(needle);
        if (matchIdx < 0) throw new Error(`Expected ${JSON.stringify(needle)} inside ${JSON.stringify(full)}`);
        const endIdx = matchIdx + needle.length;
        const startNode = nodes.find((n) => matchIdx >= n.start && matchIdx < n.end);
        const endNode = nodes.find((n) => endIdx > n.start && endIdx <= n.end);
        const range = document.createRange();
        range.setStart(startNode.node, matchIdx - startNode.start);
        range.setEnd(endNode.node, endIdx - endNode.start);
        const sel = window.getSelection();
        sel.removeAllRanges();
        sel.addRange(range);
        document.dispatchEvent(new Event("selectionchange"));
      }, world.cjkId);

      const quoteBtn = page.locator(".selection-quote-popover").getByRole("button", { name: "Quote" });
      await expect(quoteBtn).toBeVisible();
      await quoteBtn.click();
      const chip = page.locator(".composer-reply");
      await expect(chip).toContainText("…www.example.org/pack）。🙂");
      await page.getByRole("button", { name: "Cancel reply" }).click();

      // Enter message-selection mode and verify clicking an inline link reaches document
      // (as `installDesktopLinks` requires) without toggling selection on that message.
      // The newest message: the menu closes when its message is out of view.
      const replyArticle = page.locator(`article[data-message-id="${world.replyId}"]`);
      const more = replyArticle.locator('summary[aria-label="More message actions"]');
      await more.focus();
      await more.click();
      await replyArticle.getByRole("menuitem", { name: "Select messages" }).click();

      const bar = page.getByRole("region", { name: "Message selection actions" });
      await expect(bar.getByText("1 message selected")).toBeVisible();

      await page.evaluate(() => {
        window.__clickedLinkHref = null;
        document.addEventListener(
          "click",
          (event) => {
            const link = event.target instanceof Element ? event.target.closest("a.message-inline-link") : null;
            if (link) {
              window.__clickedLinkHref = link.getAttribute("href");
              event.preventDefault();
            }
          },
          { once: true },
        );
      });
      await trailLink.click();
      await expect.poll(() => page.evaluate(() => window.__clickedLinkHref)).toBe("https://example.com/trail");
      await expect(bar.getByText("1 message selected")).toBeVisible();
      const cjkRow = page.locator(".message-select-row", { has: cjkArticle });
      await expect(cjkRow.getByRole("checkbox")).toHaveAttribute("aria-checked", "false");
    },
  },
];
