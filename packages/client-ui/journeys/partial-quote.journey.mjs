import { ACCOUNT } from "../scenes/accounts.mjs";
import { standardWorld } from "../scenes/scenes.mjs";

const SEED_BODY = "Let's meet Tuesday at 3pm near the station, or Tuesday at 5pm if the train is late";

/** Measure viewport start/end points of a substring inside a quotable message paragraph. */
async function measureSubstringDrag(page, messageId, substring, occurrence = 0) {
  await page.locator(`article[data-message-id="${messageId}"]`).scrollIntoViewIfNeeded();
  return page.evaluate(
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
      if (matchIdx < 0) throw new Error(`Substring ${JSON.stringify(text)} (#${occ}) not found`);
      const endIdx = matchIdx + text.length;
      const startNode = nodes.find((n) => matchIdx >= n.start && matchIdx <= n.end);
      const endNode = nodes.find((n) => endIdx >= n.start && endIdx <= n.end);
      const startChar = document.createRange();
      startChar.setStart(startNode.node, matchIdx - startNode.start);
      startChar.setEnd(startNode.node, Math.min(startNode.node.nodeValue.length, matchIdx - startNode.start + 1));
      const endChar = document.createRange();
      endChar.setStart(endNode.node, Math.max(0, endIdx - endNode.start - 1));
      endChar.setEnd(endNode.node, endIdx - endNode.start);
      const firstRect = startChar.getBoundingClientRect();
      const lastRect = endChar.getBoundingClientRect();
      return {
        startX: firstRect.left + 1,
        startY: firstRect.top + firstRect.height / 2,
        endX: lastRect.right - 1,
        endY: lastRect.top + lastRect.height / 2,
      };
    },
    { id: messageId, text: substring, occ: occurrence },
  );
}

/** Drag-select a substring with the visible pointer so the selection hover Quote pill appears. */
async function dragSelectSubstring(page, messageId, substring, occurrence = 0) {
  const { startX, startY, endX, endY } = await measureSubstringDrag(page, messageId, substring, occurrence);
  await page.mouse.move(startX, startY, { steps: 8 });
  await page.mouse.down();
  await page.mouse.move(endX, endY, { steps: 14 });
  await page.mouse.up();
}

export default {
  description:
    "Highlight a phrase in a message to open the floating Quote pill, stage the partial excerpt in the composer, and send verified partial-text replies.",
  viewport: "desktop",
  setup: standardWorld,
  route: "chat",
  target: (world) => ({ account: ACCOUNT.id, thread: world.mei }),
  ready: async ({ page, expect }) => {
    await expect(page.getByText("I booked the place near the station")).toBeVisible();
  },
  run: async ({ page, expect, sim, world, video }) => {
    const conversation = page.getByRole("region", { name: "Conversation" });

    await video.chapter("Highlight to quote", "Select part of a message to open the floating Quote pill");
    const before = await sim.messages(world.mei);
    await sim.advance(30);
    await sim.inbound(world.mei, SEED_BODY);
    await sim.settled(world.mei, before.length + 1);
    const messages = await sim.messages(world.mei);
    const target = messages.find((m) => m.body === SEED_BODY);
    if (!target) throw new Error("Seeded target message missing");
    await expect(conversation.locator(`article[data-message-id="${target.id}"]`)).toBeVisible();
    await video.pause(500);

    await video.caption("Drag-select a phrase — the floating Quote pill appears above the highlight");
    await dragSelectSubstring(page, target.id, "Tuesday at 5pm", 0);
    const popover = page.locator(".selection-quote-popover");
    const quoteBtn = popover.getByRole("button", { name: "Quote" });
    await expect(popover).toBeInViewport();
    await video.pause(1200);

    await video.caption("Click Quote to stage just that excerpt in the composer");
    await quoteBtn.click();
    const chip = page.locator(".composer-reply");
    await expect(chip).toBeVisible();
    await expect(chip).toContainText("…Tuesday at 5pm…");
    await expect(chip).toContainText("Excerpt");
    await video.pause(1100);

    await video.caption("Type a reply and send — only the verified excerpt is quoted");
    const composer = page.getByRole("textbox", { name: "Message" });
    await composer.click();
    await video.type(composer, "5pm works much better — see you then!", { delay: 30 });
    await video.pause(300);
    await composer.press("Enter");
    const firstReply = conversation.locator("article.message.own", { hasText: "5pm works much better — see you then!" });
    await expect(firstReply.locator(".quote-preview")).toContainText("…Tuesday at 5pm…");
    await video.pause(1200);

    await video.caption("Repeated words keep their exact occurrence index");
    await dragSelectSubstring(page, target.id, "Tuesday", 1);
    await expect(popover).toBeInViewport();
    await video.pause(700);
    await quoteBtn.click();
    await expect(chip).toContainText("…Tuesday…");
    await composer.click();
    await video.type(composer, "Confirming the second Tuesday", { delay: 30 });
    await composer.press("Enter");
    const secondReply = conversation.locator("article.message.own", { hasText: "Confirming the second Tuesday" });
    await expect(secondReply.locator(".quote-preview")).toContainText("…Tuesday…");
    await video.caption(null);
    await video.pause(1600);
  },
};
