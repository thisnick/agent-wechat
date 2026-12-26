// Message reminders (#1436) and batch recall (#1413) visual review scenes.
import { ACCOUNT } from "./accounts.mjs";
import { standardWorld } from "./shared.mjs";

async function remindersWorld(sim) {
  const world = await standardWorld(sim);
  await sim.advance(30);
  await sim.inbound(world.mei, "Remember to submit the Q4 travel receipts before Friday at 5 PM!");
  await sim.advance(30);
  await sim.inbound(world.group, "Confirm carpool pickup spot with Daniel before the weekend trip.", { sender: world.daniel });
  const meiMsgs = await sim.settled(world.mei, 6);
  const groupMsgs = await sim.settled(world.group, 5);
  const receiptMsg = meiMsgs.find((m) => m.body?.includes("Q4 travel receipts"));
  const carpoolMsg = groupMsgs.find((m) => m.body?.includes("Confirm carpool pickup spot"));
  if (!receiptMsg || !carpoolMsg) throw new Error("Expected seeded reminder messages");
  // Deterministic future ISO timestamps so Argos screenshots never drift with wall clock.
  await sim.client.addMessageReminder(ACCOUNT.id, { messageId: receiptMsg.id, remindAt: "2029-12-26T09:00:00Z" });
  await sim.client.addMessageReminder(ACCOUNT.id, { messageId: carpoolMsg.id, remindAt: "2029-12-27T18:00:00Z" });
  return { ...world, receiptMsgId: receiptMsg.id, carpoolMsgId: carpoolMsg.id };
}

async function batchRecallWorld(sim) {
  const world = await standardWorld(sim);
  await sim.advance(30);
  await sim.inbound(world.mei, "Uploading draft v1 now — wait, that has the old pricing table.", { self: true });
  await sim.advance(15);
  await sim.inbound(world.mei, "Let me recall these two and send the clean export.", { self: true });
  const msgs = await sim.settled(world.mei, 7);
  const own1 = msgs.find((m) => m.body?.includes("old pricing table"));
  const own2 = msgs.find((m) => m.body?.includes("clean export"));
  if (!own1 || !own2) throw new Error("Expected own messages for batch recall scene");
  return { ...world, own1Id: own1.id, own2Id: own2.id };
}

export const remindersAndRecallScenes = [
  {
    name: "message-reminders-list",
    route: "chat",
    description: "Messages sidebar header Reminders button with count badge and open upcoming reminders popover.",
    viewports: ["desktop"],
    setup: remindersWorld,
    target: (world) => ({ account: ACCOUNT.id, thread: world.mei }),
    ready: async ({ page, expect, world }) => {
      await expect(page.locator(`article[data-message-id="${world.receiptMsgId}"]`)).toBeVisible();
    },
    actions: async ({ page, expect }) => {
      await page.getByRole("button", { name: /^Message reminders/ }).click();
      const popover = page.getByRole("dialog", { name: "Message reminders" });
      await expect(popover).toBeVisible();
      await expect(popover.getByText("Q4 travel receipts")).toBeVisible();
      await expect(popover.getByText("Confirm carpool pickup spot")).toBeVisible();
    },
  },
  {
    name: "message-reminders-dialog",
    route: "chat",
    description: "Remind me scheduling dialog opened from a message menu with presets and date/time inputs.",
    viewports: ["desktop", "narrow"],
    setup: remindersWorld,
    target: (world) => ({ account: ACCOUNT.id, thread: world.mei }),
    ready: async ({ page, expect, world }) => {
      await expect(page.locator(`article[data-message-id="${world.receiptMsgId}"]`)).toBeVisible();
    },
    actions: async ({ page, expect, world }) => {
      const msg = page.locator(`article[data-message-id="${world.receiptMsgId}"]`);
      await msg.hover();
      await msg.locator("details.message-menu > summary").click();
      await msg.getByRole("menuitem", { name: "Remind me…" }).click();
      const dialog = page.getByRole("dialog", { name: "Remind me" });
      await expect(dialog).toBeVisible();
      // Deterministic date & time inputs so screenshot baselines stay stable across days.
      await dialog.getByLabel("Date", { exact: true }).fill("2029-12-26");
      await dialog.getByLabel("Time", { exact: true }).fill("09:00");
      await expect(dialog.getByRole("button", { name: "Set reminder" })).toBeVisible();
    },
  },
  {
    name: "message-reminders-empty",
    route: "chats",
    description: "Reminders popover empty state on desktop and narrow screens when no reminders are scheduled.",
    viewports: ["desktop", "narrow"],
    setup: standardWorld,
    target: () => ({ account: ACCOUNT.id }),
    ready: async ({ page, expect }) => {
      await expect(page.getByRole("button", { name: /^Message reminders/ })).toBeVisible();
    },
    actions: async ({ page, expect }) => {
      await page.getByRole("button", { name: /^Message reminders/ }).click();
      const popover = page.getByRole("dialog", { name: "Message reminders" });
      await expect(popover).toBeVisible();
      await expect(popover.getByText("No upcoming message reminders.")).toBeVisible();
    },
  },
  {
    name: "batch-recall-bar",
    route: "chat",
    description: "Multi-select bar with two own messages selected and Recall positioned last before Cancel.",
    viewports: ["desktop", "narrow", "compact"],
    setup: batchRecallWorld,
    target: (world) => ({ account: ACCOUNT.id, thread: world.mei }),
    ready: async ({ page, expect, world }) => {
      await expect(page.locator(`article[data-message-id="${world.own1Id}"]`)).toBeVisible();
      await expect(page.locator(`article[data-message-id="${world.own2Id}"]`)).toBeVisible();
    },
    actions: async ({ page, expect, world }) => {
      const msg1 = page.locator(`article[data-message-id="${world.own1Id}"]`);
      await msg1.scrollIntoViewIfNeeded();
      const more = msg1.locator("details.message-menu > summary");
      await more.focus();
      await more.click();
      await msg1.getByRole("menuitem", { name: "Select messages" }).click();
      const row2 = page.locator(".message-select-row", { has: page.locator(`article[data-message-id="${world.own2Id}"]`) });
      await row2.getByRole("checkbox").click();
      const bar = page.getByRole("region", { name: "Message selection actions" });
      await expect(bar.getByRole("button", { name: "Recall (2)" })).toBeEnabled();
      const viewport = page.viewportSize();
      if (viewport && viewport.width >= 1000) {
        const mids = await bar.evaluate((el) =>
          [el.querySelector(".forward-selection-meta strong"), ...el.querySelectorAll(".forward-selection-actions button")].filter(Boolean).map((node) => {
            const rect = node.getBoundingClientRect();
            return rect.top + rect.height / 2;
          }),
        );
        expect(Math.max(...mids) - Math.min(...mids), "batch recall bar stays on one row on desktop").toBeLessThanOrEqual(4);
      }
    },
  },
  {
    name: "batch-recall-disabled-tooltip",
    route: "chat",
    description: "Multi-select bar with disabled Recall button revealing its reason tooltip on focus or tap inside the viewport.",
    viewports: ["desktop", "narrow", "compact"],
    setup: standardWorld,
    target: (world) => ({ account: ACCOUNT.id, thread: world.mei }),
    ready: async ({ page, expect, world }) => {
      await expect(page.locator(`article[data-message-id="${world.booked}"]`)).toBeVisible();
    },
    actions: async ({ page, expect, world }) => {
      const targetMsg = page.locator(`article[data-message-id="${world.booked}"]`);
      await targetMsg.scrollIntoViewIfNeeded();
      const more = targetMsg.locator('summary[aria-label="More message actions"]');
      await more.focus();
      await more.click();
      await targetMsg.getByRole("menuitem", { name: "Select messages" }).click();
      const bar = page.getByRole("region", { name: "Message selection actions" });
      const recallBtn = bar.getByRole("button", { name: "Recall" });
      await expect(recallBtn).toHaveAttribute("aria-disabled", "true");
      await expect(recallBtn).toHaveAccessibleDescription(/Recall is only available for your own recent messages\./);
      await expect(page.getByRole("tooltip")).toHaveCount(0);

      // Reveal via keyboard focus on desktop and tap/click on smaller viewports.
      const viewport = page.viewportSize();
      if (viewport && viewport.width <= 320) {
        await recallBtn.tap({ force: true });
      } else if (viewport && viewport.width < 1000) {
        await recallBtn.click({ force: true });
      } else {
        await recallBtn.focus();
      }

      const tooltip = page.getByRole("tooltip");
      await expect(tooltip).toBeVisible();
      await expect(tooltip).toContainText("Recall is only available for your own recent messages.");
      // Clicking/tapping never opens the batch recall confirmation dialog.
      await expect(page.getByRole("dialog")).toHaveCount(0);
      const box = await tooltip.boundingBox();
      expect(box, "tooltip bounding box").not.toBeNull();
      if (viewport && box) {
        expect(box.x, "tooltip stays inside left viewport edge").toBeGreaterThanOrEqual(8);
        expect(box.x + box.width, "tooltip stays inside right viewport edge").toBeLessThanOrEqual(viewport.width - 8);
        expect(box.y, "tooltip stays inside top viewport edge").toBeGreaterThanOrEqual(8);
        expect(box.y + box.height, "tooltip stays inside bottom viewport edge").toBeLessThanOrEqual(viewport.height - 8);
      }
    },
  },
  {
    name: "batch-recall-dialog",
    route: "chat",
    description: "Batch recall dialog showing partial outcome with Recalled and Check status pills.",
    viewports: ["desktop"],
    setup: batchRecallWorld,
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
                id: "op-rec-1",
                accountId: ACCOUNT.id,
                kind: "message_recall",
                state: "succeeded",
                result: { messageId: world.own1Id, threadId: world.mei },
                createdAt: "2026-12-25T10:00:00Z",
                updatedAt: "2026-12-25T10:00:01Z",
              },
              {
                id: "op-rec-2",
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
      await page.route("**/v1/accounts/*/account-operations/op-rec-1", (route) =>
        route.fulfill({
          status: 200,
          contentType: "application/json",
          body: JSON.stringify({
            id: "op-rec-1",
            accountId: ACCOUNT.id,
            kind: "message_recall",
            state: "succeeded",
            result: { messageId: world.own1Id, threadId: world.mei },
            createdAt: "2026-12-25T10:00:00Z",
            updatedAt: "2026-12-25T10:00:01Z",
          }),
        }),
      );
      await page.route("**/v1/accounts/*/account-operations/op-rec-2", (route) =>
        route.fulfill({
          status: 200,
          contentType: "application/json",
          body: JSON.stringify({
            id: "op-rec-2",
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
    },
    actions: async ({ page, expect, world }) => {
      const msg1 = page.locator(`article[data-message-id="${world.own1Id}"]`);
      await msg1.hover();
      await msg1.locator("details.message-menu > summary").click();
      await msg1.getByRole("menuitem", { name: "Select messages" }).click();
      const row2 = page.locator(".message-select-row", { has: page.locator(`article[data-message-id="${world.own2Id}"]`) });
      await row2.getByRole("checkbox").click();
      await page.getByRole("button", { name: "Recall (2)" }).click();
      const confirm = page.getByRole("dialog", { name: "Recall 2 messages?" });
      await expect(confirm).toBeVisible();
      await confirm.getByRole("button", { name: "Recall 2 messages" }).click();
      const done = page.getByRole("dialog", { name: "Batch recall finished (1 of 2)" });
      await expect(done).toBeVisible();
      await expect(done.getByText("Recalled", { exact: true })).toBeVisible();
      await expect(done.getByRole("button", { name: "Check status" })).toBeVisible();
    },
  },
];
