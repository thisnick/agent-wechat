import { ACCOUNT } from "./accounts.mjs";
import { standardWorld } from "./shared.mjs";

async function favoritesWorld(sim) {
  return sim.snapshot("favorites", async () => {
    const base = await standardWorld(sim);
    const { items } = await sim.seedFavorites();
    const chatHistory = items.find((item) => item.type === "chat_history");
    if (!chatHistory) throw new Error("Seeded favorites did not include a chat_history item");
    return { ...base, chatHistoryFavoriteId: String(chatHistory.id) };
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
      const detail = page.locator(".fav-detail-pane");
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
