import { ACCOUNT } from "./accounts.mjs";
import { standardWorld } from "./shared.mjs";

async function favoritesWorld(sim) {
  return sim.snapshot("favorites", async () => {
    const base = await standardWorld(sim);
    const { items } = await sim.seedFavorites();
    const chatHistory = items.find((item) => item.type === "chat_history");
    const note = items.find((item) => item.type === "note");
    if (!chatHistory) throw new Error("Seeded favorites did not include a chat_history item");
    if (!note) throw new Error("Seeded favorites did not include a note item");
    return { ...base, chatHistoryFavoriteId: String(chatHistory.id), noteFavoriteId: String(note.id) };
  });
}

export const favoritesScenes = [
  {
    name: "favorites-list-detail",
    route: "favorite",
    description: "Two-pane Favorites workspace with filters, tags, cloud quota bar and saved chat history detail.",
    viewports: ["desktop", "narrow"],
    setup: favoritesWorld,
    target: (world) => ({ account: ACCOUNT.id, favorite: world.chatHistoryFavoriteId }),
    ready: async ({ page, expect }) => {
      const detail = page.locator(".fav-detail-card");
      await expect(detail.getByRole("heading", { name: "Weekend Trail Crew" })).toBeVisible();
      await expect(detail.getByText("Meeting at Tennessee Valley trailhead at 8:00am.")).toBeVisible();
      await expect(detail.getByText(/trail-loop-map\.jpg/)).toBeVisible();
      const viewport = page.viewportSize();
      if (!viewport || viewport.width > 720) {
        await expect(page.getByText("128 MB of 2 GB")).toBeVisible();
      }
    },
  },
  {
    name: "favorites-new-note",
    route: "favorite-new",
    description: "Distraction-free Favorites creator for composing a new note or text snippet.",
    viewports: ["desktop", "narrow"],
    setup: favoritesWorld,
    target: () => ({ account: ACCOUNT.id }),
    ready: async ({ page, expect }) => {
      await expect(page.locator(".fav-editor")).toBeVisible();
      const viewport = page.viewportSize();
      if (!viewport || viewport.width > 720) {
        await expect(page.getByText("128 MB of 2 GB")).toBeVisible();
      }
    },
    actions: async ({ page, expect }) => {
      const editor = page.locator(".fav-editor");
      await editor.fill(
        "Design review checklist\n- Verify quota info popover in light and dark themes\n- Confirm unconfirmed-save banner preserves note draft",
      );
      await expect(page.locator(".fav-save-btn")).toBeEnabled();
    },
  },
  {
    name: "favorites-note-conflict",
    route: "favorite",
    description: "Favorites plain-text note editor showing the amber conflicting edit banner with open conflict copy action.",
    viewports: ["desktop"],
    setup: favoritesWorld,
    target: (world) => ({ account: ACCOUNT.id, favorite: world.noteFavoriteId }),
    prepare: async ({ page, world }) => {
      await page.route(/\/v1\/accounts\/[^/]+\/favorites\/\d+\/note$/, async (route) => {
        if (route.request().method() !== "PUT") return route.fallback();
        return route.fulfill({
          json: {
            id: Number(world.noteFavoriteId),
            outcome: "conflict_copy",
            conflictCopyId: Number(world.chatHistoryFavoriteId),
            serviceCode: null,
            profileError: null,
          },
        });
      });
    },
    ready: async ({ page, expect }) => {
      await expect(page.getByRole("heading", { name: "Kyoto autumn checklist" })).toBeVisible();
      await expect(page.getByRole("button", { name: "Edit" })).toBeVisible();
      await expect(page.getByText("128 MB of 2 GB")).toBeVisible();
    },
    actions: async ({ page, expect }) => {
      await page.getByRole("button", { name: "Edit" }).click();
      const editor = page.locator(".fav-editor");
      await expect(editor).toBeVisible();
      await expect(page.locator(".fav-save-btn")).toBeDisabled();
      const existing = await editor.inputValue();
      await editor.fill(`${existing}\n• Pack compact travel tripod`);
      await expect(page.locator(".fav-save-btn")).toBeEnabled();
      await page.locator(".fav-save-btn").click();
      await expect(page.locator(".fav-conflict-banner")).toBeVisible();
      await expect(page.getByRole("button", { name: "Open conflict copy" })).toBeVisible();
      await expect(page.getByRole("button", { name: "Reload original" })).toBeVisible();
    },
  },
  {
    name: "favorites-note-edit-simulator",
    route: "favorite",
    coveredBy: "favorites-list-detail",
    description: "Plain-text note editing verifies unchanged guard, discard confirmation on cancel or switch, and saving through the simulator.",
    viewports: ["desktop"],
    setup: favoritesWorld,
    target: (world) => ({ account: ACCOUNT.id, favorite: world.noteFavoriteId }),
    ready: async ({ page, expect }) => {
      await expect(page.getByRole("heading", { name: "Kyoto autumn checklist" })).toBeVisible();
      await expect(page.getByRole("button", { name: "Edit" })).toBeVisible();
    },
    actions: async ({ page, expect }) => {
      await page.getByRole("button", { name: "Edit" }).click();
      const editor = page.locator(".fav-editor");
      await expect(editor).toBeVisible();
      await expect(page.locator(".fav-save-btn")).toBeDisabled();
      const existing = await editor.inputValue();
      expect(existing).toContain("Kyoto autumn checklist");
      expect(existing).toContain("Book Philosopher's Path tea room");
      const updated = `${existing}\n• Pack compact travel tripod`;
      await editor.fill(updated);
      await expect(page.locator(".fav-save-btn")).toBeEnabled();

      // Cancel while dirty opens the discard confirmation dialog and Keep editing preserves the draft.
      await page.getByRole("button", { name: "Cancel" }).click();
      await expect(page.getByRole("heading", { name: "Discard unsaved changes?" })).toBeVisible();
      await page.getByRole("button", { name: "Keep editing" }).click();
      await expect(editor).toHaveValue(updated);

      // Switching favorites while dirty also prompts before discarding edits.
      await page.getByRole("button", { name: /Weekend Trail Crew/ }).click();
      await expect(page.getByRole("heading", { name: "Discard unsaved changes?" })).toBeVisible();
      await page.getByRole("button", { name: "Keep editing" }).click();
      await expect(editor).toHaveValue(updated);

      // Saving persists through the real simulator PUT /favorites/{id}/note pipeline.
      await page.locator(".fav-save-btn").click();
      await expect(page.locator(".fav-prose")).toContainText("Pack compact travel tripod");
      await expect(page.getByRole("button", { name: "Edit" })).toBeVisible();

      // Switch to Weekend Trail Crew to match coveredBy screenshot target.
      await page.getByRole("button", { name: /Weekend Trail Crew/ }).click();
      await expect(page.getByRole("heading", { name: "Weekend Trail Crew" })).toBeVisible();
    },
  },
  {
    name: "favorites-empty",
    route: "favorites",
    description: "Favorites empty state with new note call to action and one-time chat save tip.",
    viewports: ["desktop"],
    setup: standardWorld,
    target: () => ({ account: ACCOUNT.id }),
    ready: async ({ page, expect }) => {
      await expect(page.getByRole("heading", { name: "No saved favorites yet" })).toBeVisible();
      await expect(page.getByText("Use a message’s More menu in Chats to save it here.")).toBeVisible();
    },
  },
];
