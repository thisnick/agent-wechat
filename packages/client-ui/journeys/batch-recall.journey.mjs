// Temporary PR journey: multi-select own messages, confirm batch recall, and inspect per-message outcomes.
import { ACCOUNT } from "../scenes/accounts.mjs";
import { standardWorld } from "../scenes/scenes.mjs";

export default {
  description: "Select multiple own messages, confirm batch recall from the selection bar, and inspect per-message status.",
  viewport: "desktop",
  setup: async (sim) => {
    const world = await standardWorld(sim);
    await sim.advance(30);
    await sim.inbound(world.mei, "Uploading draft v1 now — wait, that has the old pricing table.", { self: true });
    await sim.advance(15);
    await sim.inbound(world.mei, "Let me recall these two and send the clean export.", { self: true });
    const msgs = await sim.settled(world.mei, 7);
    const own1 = msgs.find((m) => m.body?.includes("old pricing table"));
    const own2 = msgs.find((m) => m.body?.includes("clean export"));
    return { ...world, own1Id: own1.id, own2Id: own2.id };
  },
  route: "chat",
  target: (world) => ({ account: ACCOUNT.id, thread: world.mei }),
  prepare: async ({ page, world }) => {
    await page.route("**/v1/accounts/*/messages/recall", (route) => {
      if (route.request().method() !== "POST") return route.continue();
      return route.fulfill({
        status: 202,
        contentType: "application/json",
        body: JSON.stringify({
          items: [
            {
              id: "op-j-1",
              accountId: ACCOUNT.id,
              kind: "message_recall",
              state: "succeeded",
              result: { messageId: world.own1Id, threadId: world.mei },
              createdAt: "2026-12-25T10:00:00Z",
              updatedAt: "2026-12-25T10:00:01Z",
            },
            {
              id: "op-j-2",
              accountId: ACCOUNT.id,
              kind: "message_recall",
              state: "needs_review",
              result: { messageId: world.own2Id, threadId: world.mei },
              createdAt: "2026-12-25T10:00:00Z",
              updatedAt: "2026-12-25T10:00:01Z",
            },
          ],
        }),
      });
    });
    await page.route("**/v1/accounts/*/account-operations/op-j-1", (route) =>
      route.fulfill({
        status: 200,
        contentType: "application/json",
        body: JSON.stringify({
          id: "op-j-1",
          accountId: ACCOUNT.id,
          kind: "message_recall",
          state: "succeeded",
          result: { messageId: world.own1Id, threadId: world.mei },
          createdAt: "2026-12-25T10:00:00Z",
          updatedAt: "2026-12-25T10:00:01Z",
        }),
      }),
    );
    await page.route("**/v1/accounts/*/account-operations/op-j-2", (route) =>
      route.fulfill({
        status: 200,
        contentType: "application/json",
        body: JSON.stringify({
          id: "op-j-2",
          accountId: ACCOUNT.id,
          kind: "message_recall",
          state: "needs_review",
          result: { messageId: world.own2Id, threadId: world.mei },
          createdAt: "2026-12-25T10:00:00Z",
          updatedAt: "2026-12-25T10:00:01Z",
        }),
      }),
    );
  },
  ready: async ({ page, expect, world }) => {
    await expect(page.locator(`article[data-message-id="${world.own1Id}"]`)).toBeVisible();
    await expect(page.locator(`article[data-message-id="${world.own2Id}"]`)).toBeVisible();
  },
  run: async ({ page, expect, world, video }) => {
    const msg1 = page.locator(`article[data-message-id="${world.own1Id}"]`);
    const row2 = page.locator(".message-select-row", { has: page.locator(`article[data-message-id="${world.own2Id}"]`) });

    await video.chapter("Batch recall", "Select multiple own messages in one chat");
    await msg1.hover();
    await msg1.locator("details.message-menu > summary").click();
    await msg1.getByRole("button", { name: "Select messages" }).click();
    await row2.getByRole("checkbox").click();
    await expect(page.getByRole("button", { name: "Recall (2)" })).toBeEnabled();
    await video.pause(1000);

    await video.caption("Confirm batch recall and track each message independently");
    await page.getByRole("button", { name: "Recall (2)" }).click();
    const confirm = page.getByRole("dialog", { name: "Recall 2 messages?" });
    await expect(confirm).toBeVisible();
    await video.pause(1000);
    await confirm.getByRole("button", { name: "Recall 2 messages" }).click();

    const done = page.getByRole("dialog", { name: "Batch recall finished (1 of 2)" });
    await expect(done).toBeVisible();
    await video.pause(1600);
  },
};
