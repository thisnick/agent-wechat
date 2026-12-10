import { ACCOUNT } from "./accounts.mjs";
import { standardWorld } from "./shared.mjs";

const ANNOUNCEMENT_TEXT = "Saturday loop starts at 8:00am from Tennessee Valley trailhead.";

async function waitSucceeded(client, operation, label) {
  const deadline = Date.now() + 30_000;
  for (;;) {
    const current = await client.operation(ACCOUNT.id, operation.id);
    if (current.state === "succeeded") return current;
    if (["failed", "rejected", "cancelled", "needs_review"].includes(current.state)) {
      throw new Error(`${label} ${current.state}: ${JSON.stringify(current.result)}`);
    }
    if (Date.now() > deadline) throw new Error(`Timed out waiting for ${label}`);
    await new Promise((done) => setTimeout(done, 50));
  }
}

async function seedGroupExtras(sim) {
  const world = await standardWorld(sim);
  await waitSucceeded(sim.client, await sim.client.setGroupRemark(ACCOUNT.id, world.group, "Bay Area Hikes"), "group remark");
  await waitSucceeded(sim.client, await sim.client.setGroupSavedToContacts(ACCOUNT.id, world.group, true), "save group to contacts");
  await waitSucceeded(
    sim.client,
    await sim.client.publishGroupAnnouncement(ACCOUNT.id, world.group, ANNOUNCEMENT_TEXT, "scenes-group-announcement-1"),
    "publish group announcement",
  );
  return world;
}

export const groupExtrasScenes = [
  {
    name: "group-qr-dialog",
    route: "info",
    description: "Group QR code dialog showing the invite QR image, 7-day expiry date and open rotation popover.",
    viewports: ["desktop", "narrow"],
    setup: seedGroupExtras,
    target: (world) => ({ account: ACCOUNT.id, thread: world.group }),
    ready: async ({ page, expect }) => {
      const panel = page.getByRole("complementary", { name: "Conversation details" });
      await expect(panel).toBeVisible();
      await expect(panel.locator(".group-setting-row strong", { hasText: "Bay Area Hikes" })).toBeVisible();
      await expect(panel.getByRole("switch", { name: "Save to contacts" })).toHaveAttribute("aria-checked", "true");
      await expect(panel.getByRole("button", { name: "Group QR code" })).toBeEnabled();
    },
    actions: async ({ page, expect }) => {
      await page.getByRole("button", { name: "Group QR code" }).click();
      const dialog = page.getByRole("dialog", { name: "Group QR code" });
      await expect(dialog).toBeVisible();
      await expect(dialog.getByRole("tooltip")).toBeHidden();
      await expect(dialog.getByRole("img", { name: "Invite QR code for Bay Area Hikes" })).toBeVisible();
      await expect(dialog.getByText("Valid until Nov 21, 2023")).toBeVisible();
      await expect(dialog.getByRole("button", { name: "Save PNG" })).toBeVisible();
      await dialog.getByRole("button", { name: "About group QR code expiry" }).click();
      await expect(dialog.getByRole("tooltip")).toContainText("7-day automatic expiry");
    },
  },
  {
    name: "group-announcement-dialog",
    route: "info",
    description: "Group announcement modal showing the editor, live character counter and @All notification notice.",
    viewports: ["desktop"],
    setup: seedGroupExtras,
    target: (world) => ({ account: ACCOUNT.id, thread: world.group }),
    ready: async ({ page, expect }) => {
      const panel = page.getByRole("complementary", { name: "Conversation details" });
      await expect(panel).toBeVisible();
      await expect(panel.getByRole("button", { name: "Edit announcement" })).toBeEnabled();
    },
    actions: async ({ page, expect }) => {
      await page.getByRole("button", { name: "Edit announcement" }).click();
      const dialog = page.getByRole("dialog", { name: "Group announcement" });
      await expect(dialog).toBeVisible();
      await expect(dialog.getByText("Notifies @All members on publish")).toBeVisible();
      await expect(dialog.getByText(`${ANNOUNCEMENT_TEXT.length} / 2,000`)).toBeVisible();
      await expect(dialog.getByRole("button", { name: "Publish", exact: true })).toBeDisabled();
      const edited = `${ANNOUNCEMENT_TEXT} Bring water.`;
      await dialog.getByRole("textbox", { name: "Announcement" }).fill(edited);
      await expect(dialog.getByText(`${edited.length} / 2,000`)).toBeVisible();
      await expect(dialog.getByRole("button", { name: "Publish", exact: true })).toBeEnabled();
    },
  },
  {
    name: "group-settings-extras",
    route: "info",
    coveredBy: "chat-info",
    description: "Interactive check of group remark, save to contacts, announcement publishing and group QR error handling.",
    viewports: ["desktop"],
    setup: standardWorld,
    target: (world) => ({ account: ACCOUNT.id, thread: world.group }),
    ready: async ({ page, expect }) => {
      const panel = page.getByRole("complementary", { name: "Conversation details" });
      await expect(panel).toBeVisible();
      await expect(panel.getByRole("button", { name: "Edit group remark" })).toBeEnabled();
      await expect(panel.getByRole("switch", { name: "Save to contacts" })).toHaveAttribute("aria-checked", "false");
    },
    actions: async ({ page, expect }) => {
      const panel = page.getByRole("complementary", { name: "Conversation details" });

      // 1. Set private group remark.
      await panel.getByRole("button", { name: "Edit group remark" }).click();
      const remarkDialog = page.getByRole("dialog", { name: "Group remark" });
      await remarkDialog.getByRole("textbox", { name: "Group remark" }).fill("Bay Area Hikes");
      await remarkDialog.getByRole("button", { name: "Save changes" }).click();
      await expect(remarkDialog).toBeHidden();
      await expect(panel.locator(".group-setting-row strong", { hasText: "Bay Area Hikes" })).toBeVisible();

      // 2. Toggle Save to contacts on.
      const saveSwitch = panel.getByRole("switch", { name: "Save to contacts" });
      await saveSwitch.click();
      await expect(saveSwitch).toHaveAttribute("aria-checked", "true");

      // 3. Publish a group announcement with receipt completion.
      await panel.getByRole("button", { name: "Publish announcement" }).click();
      const announceDialog = page.getByRole("dialog", { name: "Group announcement" });
      await announceDialog.getByRole("textbox", { name: "Announcement" }).fill("Bring water and layers.");
      await expect(announceDialog.getByText("23 / 2,000")).toBeVisible();
      await announceDialog.getByRole("button", { name: "Publish", exact: true }).click();
      await expect(announceDialog.getByText("Announcement published.")).toBeVisible();
      await announceDialog.getByRole("button", { name: "Done" }).click();
      await expect(announceDialog).toBeHidden();
      await expect(panel.getByText("Bring water and layers.")).toBeVisible();

      // 4. Group QR rejection surfaces a clean error banner.
      await page.route("**/v1/accounts/*/groups/*/qr-code", (route) => route.fulfill({ status: 502, json: { error: { code: "group_qr_code_unavailable" } } }));
      await panel.getByRole("button", { name: "Group QR code" }).click();
      const qrDialog = page.getByRole("dialog", { name: "Group QR code" });
      await expect(qrDialog.getByRole("alert")).toContainText("WeChat didn’t return a QR code");
      await qrDialog.getByRole("button", { name: "Close group QR code" }).click();
      await expect(qrDialog).toBeHidden();
    },
  },
];
