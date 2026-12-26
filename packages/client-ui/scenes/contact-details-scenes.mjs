import { readFile } from "node:fs/promises";
import { ACCOUNT } from "./accounts.mjs";
import { row } from "./shared.mjs";
import { prepareContactScenes } from "./contact-scene-fixtures.mjs";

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

/**
 * Shared simulator world for Contact Details, Labels, Star, and WeCom scenes:
 * signs in the primary account, creates 2 labels ("Book Club", "Work"), assigns
 * "Book Club" and Star to Mei Chen, and seeds synthetic WeCom friend Lin Wu (@Acme Corp).
 */
async function contactDetailsWorld(sim) {
  return sim.snapshot("contact-details-world", async () => {
    await sim.addAccount(ACCOUNT);
    await sim.signIn(ACCOUNT);
    const bookClub = await sim.createLabel("Book Club");
    await sim.createLabel("Work");
    await sim.setContactLabels("sim_mei", [bookClub.id]);
    await sim.starContact("sim_mei", true);
    await sim.seedWecom();
    await sim.warmAvatars(["sim_mei", "sim_daniel"], ["MC", "DP"]);
    return { bookClubId: bookClub.id };
  });
}

/** Contact details world with Mei Chen's private description and remark image populated through the real hub. */
async function contactNotesWorld(sim) {
  return sim.snapshot("contact-notes-world", async () => {
    await sim.addAccount(ACCOUNT);
    await sim.signIn(ACCOUNT);
    const bookClub = await sim.createLabel("Book Club");
    await sim.createLabel("Work");
    await sim.setContactLabels("sim_mei", [bookClub.id]);
    await sim.starContact("sim_mei", true);
    await sim.seedWecom();
    await sim.warmAvatars(["sim_mei", "sim_daniel"], ["MC", "DP"]);
    const before = await sim.client.contact(ACCOUNT.id, "sim_mei");
    const descOp = await sim.client.updateContact(ACCOUNT.id, "sim_mei", {
      description: "Met at Shanghai Design Week 2025. Prefers afternoon calls (PST).",
      expectedVersion: before.privacyVersion,
    });
    const descDone = await until(
      "Mei description mutation",
      () => sim.client.operation(ACCOUNT.id, descOp.id),
      (current) => ["succeeded", "failed", "cancelled", "needs_review"].includes(current.state),
    );
    if (descDone.state !== "succeeded") throw new Error(`Set description ${descDone.state}`);
    const photo = await readFile(new URL("../../../docs/demo/gallery/fixtures/media/afternoon-walk.jpg", import.meta.url));
    await sim.client.setContactRemarkImage(ACCOUNT.id, "sim_mei", new Uint8Array(photo), "image/jpeg");
    await until(
      "Mei description and remark image to sync",
      () => sim.client.contact(ACCOUNT.id, "sim_mei"),
      (contact) => !contact.remarkPending && Boolean(contact.description) && Boolean(contact.remarkImageRevision),
    );
    return { bookClubId: bookClub.id };
  });
}

export const contactDetailsScenes = [
  {
    name: "contact-details-profile",
    route: "contacts",
    description: "Contact card showing full profile metadata, starred state, label chips, Chats only info popover, and block control.",
    viewports: ["desktop", "narrow"],
    setup: contactDetailsWorld,
    target: () => ({ account: ACCOUNT.id }),
    prepare: prepareContactScenes,
    ready: async ({ page, expect }) => {
      await expect(row(page, "Mei Chen")).toBeVisible();
    },
    actions: async ({ page, expect }) => {
      const details = page.getByRole("button", { name: "Details for Mei Chen", exact: true });
      await details.focus();
      await details.press("Enter");
      const dialog = page.getByRole("dialog", { name: "Contact details" });
      await expect(dialog).toBeVisible();
      await expect(dialog.getByRole("button", { name: "Remove star", exact: true })).toHaveAttribute("aria-pressed", "true");
      await expect(dialog.getByText("Book Club", { exact: true })).toBeVisible();
      await expect(dialog.getByText("Coffee first.", { exact: true })).toBeVisible();
      await expect(dialog.getByText("San Francisco, California, US", { exact: true })).toBeVisible();
      await expect(dialog.getByText("Female", { exact: true })).toBeVisible();
      await expect(dialog.getByText("WeChat ID search", { exact: true })).toBeVisible();
      await expect(dialog.getByText("Private notes", { exact: true })).toBeVisible();
      await expect(dialog.getByRole("button", { name: "About private notes", exact: true })).toBeVisible();
      await expect(dialog.getByRole("button", { name: "Add description", exact: true })).toBeVisible();
      await expect(dialog.getByRole("button", { name: "Add image", exact: true })).toBeVisible();
      await expect(dialog.getByRole("switch", { name: "Block", exact: true })).toBeVisible();
      await dialog.getByRole("button", { name: "About Chats only", exact: true }).click();
      await expect(dialog.getByRole("tooltip")).toContainText("Hides your Moments, status, and activity");
    },
  },
  {
    name: "contact-private-notes-filled",
    route: "contacts",
    description: "Contact card with a populated private description and remark image thumbnail under one Private notes heading.",
    viewports: ["desktop", "narrow"],
    setup: contactNotesWorld,
    target: () => ({ account: ACCOUNT.id }),
    prepare: prepareContactScenes,
    ready: async ({ page, expect }) => {
      await expect(row(page, "Mei Chen")).toBeVisible();
    },
    actions: async ({ page, expect }) => {
      const details = page.getByRole("button", { name: "Details for Mei Chen", exact: true });
      await details.focus();
      await details.press("Enter");
      const dialog = page.getByRole("dialog", { name: "Contact details" });
      await expect(dialog).toBeVisible();
      await expect(dialog.getByText("Private notes", { exact: true })).toBeVisible();
      await expect(dialog.getByRole("textbox", { name: "Private description" })).toHaveValue(
        "Met at Shanghai Design Week 2025. Prefers afternoon calls (PST).",
      );
      await expect(dialog.getByRole("button", { name: "View remark image", exact: true })).toBeVisible();
      await expect(dialog.getByRole("button", { name: "Replace", exact: true })).toBeVisible();
      await expect(dialog.getByRole("button", { name: "Remove", exact: true })).toBeVisible();
      await expect(dialog.getByRole("button", { name: "Add description", exact: true })).toHaveCount(0);
      await expect(dialog.getByRole("button", { name: "Add image", exact: true })).toHaveCount(0);
    },
  },
  {
    name: "contact-remark-image-viewer",
    route: "contacts",
    description: "Full-size remark image dialog stacked cleanly over the contact card with Replace and Remove controls.",
    viewports: ["desktop", "narrow"],
    setup: contactNotesWorld,
    target: () => ({ account: ACCOUNT.id }),
    prepare: prepareContactScenes,
    ready: async ({ page, expect }) => {
      await expect(row(page, "Mei Chen")).toBeVisible();
    },
    actions: async ({ page, expect }) => {
      const details = page.getByRole("button", { name: "Details for Mei Chen", exact: true });
      await details.focus();
      await details.press("Enter");
      const card = page.getByRole("dialog", { name: "Contact details" });
      await expect(card.getByRole("button", { name: "View remark image", exact: true })).toBeVisible();
      await card.getByRole("button", { name: "View remark image", exact: true }).click();
      const viewer = page.getByRole("dialog", { name: /Remark image/ });
      await expect(viewer).toBeVisible();
      await expect(viewer.getByRole("button", { name: "Replace", exact: true })).toBeVisible();
      await expect(viewer.getByRole("button", { name: "Remove", exact: true })).toBeVisible();
    },
  },
  {
    name: "contact-private-notes-errors",
    route: "contacts",
    description: "Contact card showing inline validation and error feedback when saving a description or uploading a remark image fails.",
    viewports: ["desktop"],
    setup: contactNotesWorld,
    target: () => ({ account: ACCOUNT.id }),
    prepare: async ({ page }) => {
      await prepareContactScenes({ page });
      await page.route(/\/v1\/accounts\/[^/]+\/contacts\/sim_mei$/, async (route) => {
        if (route.request().method() === "PATCH") {
          return route.fulfill({ status: 400, json: { error: { code: "invalid_contact_input" } } });
        }
        return route.continue();
      });
    },
    ready: async ({ page, expect }) => {
      await expect(row(page, "Mei Chen")).toBeVisible();
    },
    actions: async ({ page, expect }) => {
      const details = page.getByRole("button", { name: "Details for Mei Chen", exact: true });
      await details.focus();
      await details.press("Enter");
      const dialog = page.getByRole("dialog", { name: "Contact details" });
      const desc = dialog.getByRole("textbox", { name: "Private description" });
      await expect(desc).toBeVisible();
      await desc.fill("Updated note that fails to save");
      await desc.blur();
      await expect(dialog.locator(".contact-remark .contact-save-status")).toContainText("Not saved");
      await dialog.locator('input[type="file"]').setInputFiles({
        name: "bad.pdf",
        mimeType: "application/pdf",
        buffer: Buffer.from("not an image"),
      });
      await expect(dialog.getByText("Image must be JPEG, PNG, WebP, or GIF up to 10 MB.")).toBeVisible();
    },
  },
  {
    name: "contact-details-wecom",
    route: "contacts",
    description: "WeCom contact card displaying company wording, custom profile fields, remark, and block switch.",
    viewports: ["desktop"],
    setup: contactDetailsWorld,
    target: () => ({ account: ACCOUNT.id }),
    prepare: prepareContactScenes,
    ready: async ({ page, expect }) => {
      await expect(row(page, "Lin Wu")).toBeVisible();
    },
    actions: async ({ page, expect }) => {
      const details = page.getByRole("button", { name: "Details for Lin Wu", exact: true });
      await details.focus();
      await details.press("Enter");
      const dialog = page.getByRole("dialog", { name: "Contact details" });
      await expect(dialog).toBeVisible();
      await expect(dialog.locator(".wecom-company")).toHaveText("@Acme Corp");
      await expect(dialog.getByText("Partner Engineering", { exact: true })).toBeVisible();
      await expect(dialog.getByRole("link", { name: "lin.wu@acme.example" })).toBeVisible();
      await expect(dialog.getByRole("textbox", { name: "Remark" })).toBeVisible();
      await expect(dialog.getByText("Private notes", { exact: true })).toHaveCount(0);
      await expect(dialog.getByRole("button", { name: "Add description", exact: true })).toHaveCount(0);
      await expect(dialog.getByRole("button", { name: "Add image", exact: true })).toHaveCount(0);
      await expect(dialog.getByRole("switch", { name: "Block", exact: true })).toBeVisible();
      await expect(dialog.getByRole("switch", { name: "Chats only", exact: true })).toHaveCount(0);
      await expect(dialog.getByRole("button", { name: "Share card…", exact: true })).toHaveCount(0);
    },
  },
  {
    name: "contact-labels",
    route: "contact-labels",
    description: "Contact labels workspace showing account labels, member counts, and assigned members.",
    viewports: ["desktop", "narrow"],
    setup: contactDetailsWorld,
    target: () => ({ account: ACCOUNT.id }),
    prepare: prepareContactScenes,
    ready: async ({ page, expect }) => {
      await expect(page.getByRole("heading", { name: "Labels", exact: true })).toBeVisible();
      await expect(page.getByRole("button", { name: /Book Club/ })).toBeVisible();
      await expect(page.getByRole("button", { name: /Work/ })).toBeVisible();
      await expect(page.locator(".contact-labels-detail-pane").getByText("Mei Chen", { exact: true })).toBeVisible();
    },
  },
  {
    name: "contacts-starred-grouped",
    route: "contacts",
    description: "Contacts sidebar with Labels utility row, quiet filter chips, starred friends grouped at top, and WeCom company suffix.",
    viewports: ["desktop", "narrow"],
    setup: contactDetailsWorld,
    target: () => ({ account: ACCOUNT.id }),
    prepare: prepareContactScenes,
    ready: async ({ page, expect }) => {
      await expect(page.getByRole("button", { name: /Labels/ })).toBeVisible();
      await expect(page.getByRole("button", { name: "Starred", exact: true })).toBeVisible();
      await expect(page.getByRole("button", { name: "WeCom", exact: true })).toBeVisible();
      await expect(page.locator(".contacts-group-heading").first()).toHaveText("Starred");
      await expect(row(page, "Mei Chen")).toBeVisible();
      await expect(row(page, "Lin Wu")).toContainText("@Acme Corp");
    },
  },
];
