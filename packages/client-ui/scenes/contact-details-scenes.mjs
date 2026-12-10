import { ACCOUNT } from "./accounts.mjs";
import { row } from "./shared.mjs";
import { prepareContactScenes } from "./contact-scene-fixtures.mjs";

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
      await expect(dialog.getByRole("switch", { name: "Block", exact: true })).toBeVisible();
      await dialog.getByRole("button", { name: "About Chats only", exact: true }).click();
      await expect(dialog.getByRole("tooltip")).toContainText("Hides your Moments, status, and activity");
    },
  },
  {
    name: "contact-details-wecom",
    route: "contacts",
    description: "WeCom contact card displaying company wording, custom profile fields, remark, block switch, and quiet WeCom info popover.",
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
      await expect(dialog.getByRole("switch", { name: "Block", exact: true })).toBeVisible();
      await expect(dialog.getByRole("switch", { name: "Chats only", exact: true })).toHaveCount(0);
      await expect(dialog.getByRole("button", { name: "Share card…", exact: true })).toHaveCount(0);
      await expect(dialog.getByRole("button", { name: "WeCom contact", exact: true })).toBeVisible();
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
