import { ACCOUNT } from "./accounts.mjs";
import { standardWorld } from "./shared.mjs";

async function seedPartialQuotes(sim) {
  const world = await standardWorld(sim);
  const before = await sim.messages(world.mei);
  await sim.advance(20);
  await sim.inbound(world.mei, "Let's meet Tuesday at 3pm near the station, or Tuesday at 5pm if the train is late");
  await sim.settled(world.mei, before.length + 1);
  const initial = await sim.messages(world.mei);
  const target = initial.find((m) => m.body?.includes("Tuesday at 5pm"));
  if (!target) throw new Error("Failed to locate seeded partial-quote target message");
  await sim.advance(20);
  await sim.client.sendText(ACCOUNT.id, world.mei, "5pm works much better — see you then!", "scenes-partial-quote-1", {
    quote: {
      messageId: target.id,
      serverId: target.serverId,
      partial: { text: "Tuesday at 5pm", occurrence: 0 },
    },
  });
  await sim.settled(world.mei, initial.length + 1);
  await sim.advance(20);
  await sim.client.sendText(ACCOUNT.id, world.mei, "Station entrance?", "scenes-partial-quote-2", {
    quote: {
      messageId: target.id,
      serverId: target.serverId,
      partial: { text: "Let's meet Tuesday" },
    },
  });
  await sim.settled(world.mei, initial.length + 2);
  const messages = await sim.messages(world.mei);
  const middleReply = messages.find((m) => m.body === "5pm works much better — see you then!");
  const prefixReply = messages.find((m) => m.body === "Station entrance?");
  return {
    ...world,
    targetId: target.id,
    middleReplyId: middleReply.id,
    prefixReplyId: prefixReply.id,
  };
}

function partialQuotesWorld(sim) {
  return sim.snapshot("partial-quotes", seedPartialQuotes);
}

/** Select a substring inside a `[data-partial-quote-message-id]` paragraph via DOM Range. */
async function selectSubstringInMessage(page, messageId, substring, occurrence = 0) {
  await page.locator(`article[data-message-id="${messageId}"]`).scrollIntoViewIfNeeded();
  await page.evaluate(
    ({ id, text, occ }) => {
      const el = document.querySelector(`[data-partial-quote-message-id="${CSS.escape(id)}"]`);
      if (!el) throw new Error(`Missing partial-quote text element for ${id}`);
      const walker = document.createTreeWalker(el, NodeFilter.SHOW_TEXT);
      const nodes = [];
      let full = "";
      while (walker.nextNode()) {
        const node = walker.currentNode;
        nodes.push({ node, start: full.length, end: full.length + node.nodeValue.length });
        full += node.nodeValue;
      }
      let matchIdx = -1;
      let seen = 0;
      for (let i = 0; i <= full.length - text.length; i++) {
        if (full.startsWith(text, i)) {
          if (seen === occ) {
            matchIdx = i;
            break;
          }
          seen++;
        }
      }
      if (matchIdx < 0) throw new Error(`Substring ${JSON.stringify(text)} (#${occ}) not found in ${JSON.stringify(full)}`);
      const endIdx = matchIdx + text.length;
      const startNode = nodes.find((n) => matchIdx >= n.start && matchIdx <= n.end);
      const endNode = nodes.find((n) => endIdx >= n.start && endIdx <= n.end);
      const range = document.createRange();
      range.setStart(startNode.node, matchIdx - startNode.start);
      range.setEnd(endNode.node, endIdx - endNode.start);
      const sel = window.getSelection();
      sel.removeAllRanges();
      sel.addRange(range);
      document.dispatchEvent(new Event("selectionchange"));
    },
    { id: messageId, text: substring, occ: occurrence },
  );
}

export const partialQuoteScenes = [
  {
    name: "partial-quote-received",
    description: "Settled partial-text quote replies showing verified excerpt ellipses alongside the original message.",
    route: "chat",
    viewports: ["desktop"],
    setup: partialQuotesWorld,
    target: (world) => ({ account: ACCOUNT.id, thread: world.mei }),
    ready: async ({ page, expect, world }) => {
      const middle = page.locator(`article[data-message-id="${world.middleReplyId}"]`);
      const prefix = page.locator(`article[data-message-id="${world.prefixReplyId}"]`);
      await expect(middle.locator(".quote-preview")).toContainText("…Tuesday at 5pm…");
      await expect(prefix.locator(".quote-preview")).toContainText("Let's meet Tuesday…");
    },
  },
  {
    name: "partial-quote-selection-popover",
    description: "Highlighting a substring inside a text message floats the Quote selection pill above the highlight.",
    route: "chat",
    viewports: ["desktop"],
    setup: partialQuotesWorld,
    target: (world) => ({ account: ACCOUNT.id, thread: world.mei }),
    ready: async ({ page, expect, world }) => {
      await expect(page.locator(`article[data-message-id="${world.targetId}"]`)).toBeVisible();
    },
    actions: async ({ page, expect, world }) => {
      await selectSubstringInMessage(page, world.targetId, "Tuesday at 5pm", 0);
      const popover = page.locator(".selection-quote-popover");
      await expect(popover).toBeVisible();
      await expect(popover).toBeInViewport();
      await expect(popover.getByRole("button", { name: "Quote" })).toBeVisible();
    },
  },
  {
    name: "partial-quote-composer-chip",
    description: "Clicking the selection Quote pill stages the partial excerpt preview and Excerpt badge in the composer.",
    route: "chat",
    viewports: ["desktop"],
    setup: partialQuotesWorld,
    target: (world) => ({ account: ACCOUNT.id, thread: world.mei }),
    ready: async ({ page, expect, world }) => {
      await expect(page.locator(`article[data-message-id="${world.targetId}"]`)).toBeVisible();
    },
    actions: async ({ page, expect, world }) => {
      await selectSubstringInMessage(page, world.targetId, "Tuesday", 1);
      const quoteBtn = page.locator(".selection-quote-popover").getByRole("button", { name: "Quote" });
      await expect(quoteBtn).toBeInViewport();
      await quoteBtn.click();

      const chip = page.locator(".composer-reply");
      await expect(chip).toBeVisible();
      await expect(chip).toContainText("…Tuesday…");
      await expect(chip).toContainText("Excerpt");
    },
  },
  {
    name: "partial-quote-compose-and-send",
    coveredBy: "partial-quote-composer-chip",
    description: "Verifies clicking the selection Quote pill stages the partial excerpt in the composer and sends a verified partial quote.",
    route: "chat",
    viewports: ["desktop"],
    setup: partialQuotesWorld,
    target: (world) => ({ account: ACCOUNT.id, thread: world.mei }),
    ready: async ({ page, expect, world }) => {
      await expect(page.locator(`article[data-message-id="${world.targetId}"]`)).toBeVisible();
    },
    actions: async ({ page, expect, world }) => {
      const sentBodies = [];
      await page.route(/\/v1\/accounts\/[^/]+\/sends$/, (route) => {
        if (route.request().method() === "POST") {
          sentBodies.push(route.request().postDataJSON());
        }
        return route.continue();
      });
      await selectSubstringInMessage(page, world.targetId, "Tuesday", 1);
      const quoteBtn = page.locator(".selection-quote-popover").getByRole("button", { name: "Quote" });
      await expect(quoteBtn).toBeInViewport();
      // A small scroll adjustment (such as a layout/font reflow or slight scroll) must keep
      // the popover anchored while the highlighted text remains in view.
      await page.locator(".messages").evaluate(async (el) => {
        el.scrollTop = Math.max(0, el.scrollTop - 8);
        await new Promise((done) => requestAnimationFrame(() => requestAnimationFrame(done)));
      });
      await expect(quoteBtn).toBeInViewport();
      await quoteBtn.click();

      const chip = page.locator(".composer-reply");
      await expect(chip).toBeVisible();
      await expect(chip).toContainText("…Tuesday…");
      await expect(chip).toContainText("Excerpt");

      await page.getByRole("textbox", { name: "Message" }).fill("Confirming the second Tuesday");
      await page.locator("button.send-btn").click();

      const replyBubble = page.locator("article.message.own", { hasText: "Confirming the second Tuesday" });
      await expect(replyBubble.locator(".quote-preview")).toContainText("…Tuesday…");
      const sent = sentBodies.find((body) => body.text === "Confirming the second Tuesday");
      expect(sent?.quote?.partial).toEqual({ text: "Tuesday", occurrence: 1 });
    },
  },
];
