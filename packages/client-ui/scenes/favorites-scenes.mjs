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

async function favoritesMediaWorld(sim) {
  return sim.snapshot("favorites-media", async () => {
    const base = await standardWorld(sim);
    const { items } = await sim.seedFavorites({ includeMedia: true });
    const photo = items.find((item) => item.type === "image");
    const video = items.find((item) => item.type === "video");
    const file = items.find((item) => item.type === "file");
    const richNote = items.find((item) => item.type === "note" && item.source?.sourceId === "sim_seed_rich_note_1");
    if (!photo) throw new Error("Seeded media favorites did not include an image item");
    if (!video) throw new Error("Seeded media favorites did not include a video item");
    if (!file) throw new Error("Seeded media favorites did not include a file item");
    if (!richNote) throw new Error("Seeded media favorites did not include the rich note item");
    return {
      ...base,
      photoFavoriteId: String(photo.id),
      videoFavoriteId: String(video.id),
      fileFavoriteId: String(file.id),
      richNoteFavoriteId: String(richNote.id),
    };
  });
}

async function waitForLoadedImages(page, selector, expectedCount, expect) {
  const images = page.locator(selector);
  await expect(images).toHaveCount(expectedCount);
  await expect
    .poll(() => images.evaluateAll((nodes) => nodes.every((node) => node instanceof HTMLImageElement && node.complete && node.naturalWidth > 0)))
    .toBe(true);
}

async function waitForDesktopSidebarThumbs(page, expect) {
  const viewport = page.viewportSize();
  if (!viewport || viewport.width > 720) {
    await expect(page.getByText("128 MB of 2 GB")).toBeVisible();
    await waitForLoadedImages(page, ".fav-row-thumb img", 3, expect);
  }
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
      await editor.fill("Design review checklist\n- Verify cloud quota bar in light and dark themes\n- Confirm unconfirmed-save banner preserves note draft");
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
  {
    name: "favorites-photo-detail",
    route: "favorite",
    description: "Photo favorite detail showing the loaded image preview alongside sidebar thumbnails on desktop.",
    viewports: ["desktop", "narrow"],
    setup: favoritesMediaWorld,
    target: (world) => ({ account: ACCOUNT.id, favorite: world.photoFavoriteId }),
    ready: async ({ page, expect }) => {
      const detail = page.locator(".fav-detail-card");
      await expect(detail.getByRole("heading", { name: "Marin Headlands Sunset" })).toBeVisible();
      await expect(detail.getByRole("button", { name: "Open photo" })).toBeVisible();
      await waitForLoadedImages(page, ".fav-detail-card .fav-photo-card img", 1, expect);
      await expect(detail.locator(".fav-photo-bar").getByRole("button", { name: "Download" })).toBeVisible();
      await waitForDesktopSidebarThumbs(page, expect);
    },
  },
  {
    name: "favorites-photo-lightbox",
    route: "favorite",
    description: "Full-screen Favorites photo lightbox with centered stage image, Download action, and no single-item filmstrip or arrows.",
    viewports: ["desktop"],
    setup: favoritesMediaWorld,
    target: (world) => ({ account: ACCOUNT.id, favorite: world.photoFavoriteId }),
    ready: async ({ page, expect }) => {
      const detail = page.locator(".fav-detail-card");
      await expect(detail.getByRole("heading", { name: "Marin Headlands Sunset" })).toBeVisible();
      await expect(detail.getByRole("button", { name: "Open photo" })).toBeVisible();
      await waitForLoadedImages(page, ".fav-detail-card .fav-photo-card img", 1, expect);
      await expect(detail.locator(".fav-photo-bar").getByRole("button", { name: "Download" })).toBeVisible();
      await waitForDesktopSidebarThumbs(page, expect);
    },
    actions: async ({ page, expect }) => {
      await page.getByRole("button", { name: "Open photo" }).click();
      const viewer = page.locator("dialog.photo-viewer");
      await expect(viewer).toBeVisible();
      await expect(viewer.getByText("marin-headlands-sunset.jpg")).toBeVisible();
      await expect(viewer.getByRole("button", { name: "Download" })).toBeVisible();
      await waitForLoadedImages(page, "dialog.photo-viewer .photo-viewer-body img.media-preview", 1, expect);
      await expect(viewer.locator(".photo-thumbnails")).toHaveCount(0);
      await expect(viewer.locator(".photo-previous, .photo-next")).toHaveCount(0);
    },
  },
  {
    name: "favorites-rich-note",
    route: "favorite",
    description: "Rich Favorites note rendered from WeNoteHtmlFile HTML with an inline photo preview, file download card and Edit action.",
    viewports: ["desktop", "narrow"],
    setup: favoritesMediaWorld,
    target: (world) => ({ account: ACCOUNT.id, favorite: world.richNoteFavoriteId }),
    ready: async ({ page, expect }) => {
      const detail = page.locator(".fav-detail-card");
      await expect(detail.getByRole("heading", { name: "Marin Headlands Field Notes" })).toBeVisible();
      await expect(page.getByRole("button", { name: "Edit" })).toBeVisible();
      const rich = detail.locator(".fav-note-rich");
      await expect(rich).toBeVisible();
      await expect(rich.getByText("Attached the printable ridge route sheet for next weekend.")).toBeVisible();
      await waitForLoadedImages(page, ".fav-note-rich .fav-note-inline-attachment .fav-photo-card img", 1, expect);
      await expect(rich.locator(".fav-photo-bar").getByRole("button", { name: "Download" })).toBeVisible();
      const fileCard = rich.locator(".fav-note-inline-attachment .fav-file-card");
      await expect(fileCard).toBeVisible();
      await expect(fileCard.getByText("ridge-route-notes.pdf")).toBeVisible();
      await expect(fileCard.getByRole("button", { name: "Download" })).toBeVisible();
      await waitForDesktopSidebarThumbs(page, expect);
    },
  },
  {
    name: "favorites-rich-note-editor",
    route: "favorite",
    description: "Rich Favorites note editor displaying existing attachment chips alongside photo, video and file attachment controls.",
    viewports: ["desktop"],
    setup: favoritesMediaWorld,
    target: (world) => ({ account: ACCOUNT.id, favorite: world.richNoteFavoriteId }),
    ready: async ({ page, expect }) => {
      const detail = page.locator(".fav-detail-card");
      await expect(detail.getByRole("heading", { name: "Marin Headlands Field Notes" })).toBeVisible();
      await expect(page.getByRole("button", { name: "Edit" })).toBeVisible();
      await expect(detail.locator(".fav-note-rich")).toBeVisible();
      await waitForLoadedImages(page, ".fav-note-rich .fav-note-inline-attachment .fav-photo-card img", 1, expect);
      await waitForDesktopSidebarThumbs(page, expect);
    },
    actions: async ({ page, expect }) => {
      await page.getByRole("button", { name: "Edit" }).click();
      await expect(page.locator(".fav-editor")).toBeVisible();
      await expect(page.getByRole("button", { name: "Add photos or videos" })).toBeVisible();
      await expect(page.getByRole("button", { name: "Add file" })).toBeVisible();
      await expect(page.locator(".fav-note-att-row")).toHaveCount(2);
      await expect(page.locator(".fav-note-att-list").getByText("trail-overlook.png")).toBeVisible();
      await expect(page.locator(".fav-note-att-list").getByText("ridge-route-notes.pdf")).toBeVisible();
      await waitForLoadedImages(page, ".fav-note-att-thumb img", 1, expect);
    },
  },
  {
    name: "favorites-video-detail",
    route: "favorite",
    description: "Video favorite detail with auto-loaded cover poster, play overlay and on-demand Download button.",
    viewports: ["desktop"],
    setup: favoritesMediaWorld,
    target: (world) => ({ account: ACCOUNT.id, favorite: world.videoFavoriteId }),
    ready: async ({ page, expect }) => {
      const detail = page.locator(".fav-detail-card");
      await expect(detail.getByRole("heading", { name: "Harbor Ferry Dusk" })).toBeVisible();
      await waitForLoadedImages(page, ".fav-detail-card img.fav-video-poster-img", 1, expect);
      await expect(detail.getByRole("button", { name: "Play video" })).toBeVisible();
      await expect(detail.locator(".fav-video-foot").getByRole("button", { name: "Full screen" })).toBeVisible();
      await expect(detail.locator(".fav-video-foot").getByRole("button", { name: "Download" })).toBeVisible();
      await expect(detail.locator(".fav-video-foot").getByRole("button", { name: "Save" })).toHaveCount(0);
      await waitForDesktopSidebarThumbs(page, expect);
    },
  },
];
