import { ACCOUNT } from "./accounts.mjs";
import { row, standardWorld } from "./shared.mjs";

const wait = (ms) => new Promise((done) => setTimeout(done, ms));

async function until(what, read, done, timeoutMs = 60_000) {
  const deadline = Date.now() + timeoutMs;
  for (;;) {
    const value = await read();
    if (done(value)) return value;
    if (Date.now() > deadline) throw new Error(`Timed out waiting for ${what}`);
    await wait(50);
  }
}

async function finishOperation(sim, label, operation) {
  const done = await until(
    label,
    () => sim.client.operation(ACCOUNT.id, operation.id),
    (current) =>
      ["succeeded", "failed", "rejected", "cancelled", "needs_review"].includes(current.state) &&
      (current.state !== "succeeded" || ["complete", "partial", "superseded"].includes(current.result?.profileProjection)),
  );
  if (done.state !== "succeeded") throw new Error(`${label} ended ${done.state}`);
}

async function waitForThread(sim, threadId, check, label) {
  await until(
    label,
    async () => (await sim.client.threads(ACCOUNT.id)).items.find((item) => item.id === threadId),
    (thread) => Boolean(thread && check(thread)),
  );
}

/**
 * Account with one pinned chat, one active unpinned chat, and two muted & folded groups
 * (one with an unread message so Minimized Groups shows a quiet muted dot and preview).
 */
function foldedWorld(sim) {
  return sim.snapshot("folded-groups", async () => {
    await sim.addAccount(ACCOUNT);
    await sim.signIn(ACCOUNT);
    await sim.warmAvatars(["sim_mei", "sim_daniel"], ["MC", "DP"]);

    await sim.advance(120);
    await sim.inbound("sim_mei", "Are we still on for lunch tomorrow?");
    await sim.advance(30);
    await sim.inbound("sim_mei", "Yes, noon works great.", { self: true });
    await sim.settled("sim_mei", 2);

    const weekend = await sim.createGroup("Weekend trip", ["sim_mei", "sim_daniel"]);
    const bookClub = await sim.createGroup("Book club", ["sim_mei", "sim_daniel"]);
    await sim.warmAvatars([weekend, bookClub], []);

    await sim.advance(60);
    await sim.inbound(weekend, "Who is driving on Saturday?", { sender: "sim_mei" });
    await sim.advance(20);
    await sim.inbound(weekend, "I can bring the cooler.", { sender: "sim_daniel" });
    await sim.settled(weekend, 3);

    await sim.advance(60);
    await sim.inbound("sim_daniel", "The draft is ready for review");
    await sim.settled("sim_daniel", 1);

    await finishOperation(sim, "pin sim_mei", await sim.client.setThreadPinned(ACCOUNT.id, "sim_mei", true, "scene-pin-mei"));
    await waitForThread(sim, "sim_mei", (thread) => thread.pinned === true, "sim_mei pinned");

    for (const [label, id] of [
      ["weekend", weekend],
      ["book-club", bookClub],
    ]) {
      await finishOperation(sim, `mute ${label}`, await sim.client.setThreadMuted(ACCOUNT.id, id, true, `scene-mute-${label}`));
      await waitForThread(sim, id, (thread) => thread.muted === true, `${label} muted`);
      await finishOperation(sim, `fold ${label}`, await sim.client.setThreadFolded(ACCOUNT.id, id, true));
      await waitForThread(sim, id, (thread) => thread.folded === true, `${label} folded`);
    }

    await sim.advance(90);
    await sim.inbound(bookClub, "I brought snacks for Thursday", { sender: "sim_mei" });
    await sim.settled(bookClub, 2);

    return { mei: "sim_mei", daniel: "sim_daniel", weekend, bookClub };
  });
}

/** Enough chats to scroll the list, "Club 12" being the newest. */
function longChatList(sim) {
  return sim.snapshot("long-chat-list", async () => {
    await sim.addAccount(ACCOUNT);
    await sim.signIn(ACCOUNT);
    const clubs = [];
    for (let number = 1; number <= 12; number += 1) {
      await sim.advance(60);
      const club = await sim.createGroup(`Club ${number}`, ["sim_mei", "sim_daniel"]);
      await sim.inbound(club, "See you on Thursday", { sender: "sim_mei" });
      await sim.settled(club, 2);
      clubs.push(club);
    }
    return { clubs };
  });
}

export const foldScenes = [
  {
    name: "chat-list-keeps-scroll",
    route: "chats",
    description: "A chat in view that gets a message moves to the top without taking the scrolled chat list along.",
    viewports: ["desktop", "narrow"],
    coveredBy: "chat-list",
    setup: async (sim) => {
      const { clubs } = await longChatList(sim);
      const receive = async (number) => {
        await sim.advance(60);
        await sim.inbound(clubs[number - 1], "Bring a friend", { sender: "sim_mei" });
      };
      return { receive };
    },
    target: () => ({ account: ACCOUNT.id }),
    ready: async ({ page, expect }) => {
      for (const number of [1, 12]) await expect(row(page, `Club ${number}`)).toContainText("See you on Thursday");
    },
    actions: async ({ page, expect, world }) => {
      const list = page.locator(".chat-list");
      const position = await list.evaluate((element) => {
        element.scrollTop = 200;
        return element.scrollTop;
      });
      for (const number of [7, 6, 5]) {
        await expect(row(page, `Club ${number}`)).toBeInViewport();
        await world.receive(number);
        await expect(page.locator(".thread-list-item").first()).toContainText(`Club ${number}`);
        await expect(row(page, `Club ${number}`)).toContainText("Bring a friend");
        expect(await list.evaluate((element) => element.scrollTop), `list position after a message in Club ${number}`).toBe(position);
      }
    },
  },
  {
    name: "minimized-groups-row",
    route: "chats",
    description: "The chat list with pinned chats above a collapsed Minimized Groups row showing the latest folded preview and quiet unread dot.",
    viewports: ["desktop", "narrow"],
    setup: foldedWorld,
    target: () => ({ account: ACCOUNT.id }),
    ready: async ({ page, expect }) => {
      const minimizedRow = page.locator("[data-minimized-groups-row]");
      await expect(minimizedRow).toBeVisible();
      await expect(minimizedRow).toContainText("Minimized Groups");
      await expect(minimizedRow).toContainText("Book club:");
      await expect(minimizedRow.locator(".minimized-unread-dot")).toBeVisible();
      await expect(row(page, "Mei Chen")).toBeVisible();
      await expect(row(page, "Daniel Park")).toBeVisible();
      await expect(row(page, "Book club")).toHaveCount(0);
      await expect(row(page, "Weekend trip")).toHaveCount(0);
    },
  },
  {
    name: "minimized-groups-list",
    route: "minimized-chats",
    description: "The Minimized Groups drill-in view listing folded chats with a back header and count badge.",
    viewports: ["desktop", "narrow"],
    setup: foldedWorld,
    target: () => ({ account: ACCOUNT.id }),
    ready: async ({ page, expect }) => {
      await expect(page.getByRole("heading", { name: "Minimized Groups" })).toBeVisible();
      await expect(page.locator(".minimized-sidebar-count")).toHaveText("2");
      await expect(row(page, "Book club")).toBeVisible();
      await expect(row(page, "Weekend trip")).toBeVisible();
      await expect(row(page, "Mei Chen")).toHaveCount(0);
    },
  },
  {
    name: "minimized-group-info-popover",
    route: "info",
    description:
      "Group details side panel at narrow and compact phone sizes with the disabled Minimize group switch reason and one-tap Mute button open inside the viewport.",
    viewports: ["narrow", "compact"],
    setup: standardWorld,
    target: (world) => ({ account: ACCOUNT.id, thread: world.group }),
    ready: async ({ page, expect }) => {
      const panel = page.getByRole("complementary", { name: "Conversation details" });
      await expect(panel).toBeVisible();
      const minimizeSwitch = panel.getByRole("switch", { name: "Minimize group" });
      await expect(minimizeSwitch).toHaveAttribute("aria-disabled", "true");
      await expect(minimizeSwitch).toHaveAccessibleDescription(/Mute this group first to minimize it\./);
      await expect(panel.getByRole("button", { name: "Why minimize is unavailable" })).toBeVisible();
    },
    actions: async ({ page, expect }) => {
      const panel = page.getByRole("complementary", { name: "Conversation details" });
      const minimizeSwitch = panel.getByRole("switch", { name: "Minimize group" });
      const viewport = page.viewportSize();
      // Tapping/clicking the disabled switch itself opens the explanation popover with a one-tap Mute button.
      // Playwright's actionability check treats `aria-disabled="true"` as non-enabled even though browsers fire click/tap.
      if (viewport && viewport.width <= 320) {
        await minimizeSwitch.tap({ force: true });
      } else {
        await minimizeSwitch.click({ force: true });
      }
      const popover = page.getByRole("dialog", { name: "Why minimize is unavailable" });
      await expect(popover).toBeVisible();
      await expect(popover).toContainText("Mute this group first to minimize it.");
      await expect(popover.getByRole("button", { name: "Mute", exact: true })).toBeVisible();
      const box = await popover.boundingBox();
      const panelBox = await panel.boundingBox();
      expect(box, "popover bounding box").not.toBeNull();
      expect(panelBox, "side panel bounding box").not.toBeNull();
      if (viewport && box && panelBox) {
        expect(box.x, "popover stays inside left viewport edge").toBeGreaterThanOrEqual(8);
        expect(box.x + box.width, "popover stays inside right viewport edge").toBeLessThanOrEqual(viewport.width - 8);
        expect(box.y, "popover stays inside top viewport edge").toBeGreaterThanOrEqual(8);
        expect(box.y + box.height, "popover stays inside bottom viewport edge").toBeLessThanOrEqual(viewport.height - 8);
        expect(box.width, "popover renders unclipped full width").toBeGreaterThanOrEqual(180);
        expect(box.x, "popover escapes the narrow right side panel without horizontal clipping").toBeLessThan(panelBox.x);
      }
    },
  },
];
