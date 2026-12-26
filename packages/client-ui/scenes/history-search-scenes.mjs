// In-chat history search across an empty scan window: continues automatically while
// `nextCursor` is set, exposes Stop while scanning, and offers Load more matches when
// stopped instead of showing a false "No matches" state.
import { ACCOUNT } from "./accounts.mjs";
import { standardWorld } from "./shared.mjs";

export const historySearchScenes = [
  {
    name: "history-search-empty-window",
    route: "chat",
    description: "In-chat search paused after an empty scan window with older history left, showing Load more matches instead of No matches.",
    viewports: ["desktop"],
    setup: standardWorld,
    target: (world) => ({ account: ACCOUNT.id, thread: world.mei }),
    ready: async ({ page, expect, world }) => {
      await expect(page.locator(`article[data-message-id="${world.booked}"]`)).toBeVisible();
    },
    actions: async ({ page, expect }) => {
      let pageCalls = 0;
      let holdAbort;
      const routePattern = /\/v1\/accounts\/[^/]+\/threads\/[^/]+\/messages\?.*query=/;
      await page.route(routePattern, async (route) => {
        pageCalls += 1;
        if (pageCalls === 1) {
          return route.fulfill({
            json: { items: [], nextCursor: "scene-scan-cursor-1", scanComplete: false },
          });
        }
        // Hold the automatic continuation page open so we can assert the active
        // searching state and Stop button before stopping cleanly.
        await new Promise((resolve) => {
          holdAbort = resolve;
        });
        await route.abort("aborted").catch(() => {});
      });

      await page.getByRole("button", { name: "Find in conversation" }).click();
      await page.getByRole("textbox", { name: "Find in this chat" }).fill("older-note");

      const results = page.getByRole("region", { name: "Conversation search results" });
      await expect(results).toBeVisible();
      await expect(results.getByRole("status")).toHaveText("Searching history on this agent-wechat hub…");
      const stopButton = results.getByRole("button", { name: "Stop" });
      await expect(stopButton).toBeVisible();
      await expect(results.getByText(/No matches/)).toHaveCount(0);

      // Stop mid-scan: aborts page 2 and leaves nextCursor intact with Load more matches.
      await stopButton.click();
      holdAbort?.();
      await page.unroute(routePattern);

      await expect(results.getByRole("status")).toHaveText("0+ matches in this conversation");
      await expect(stopButton).toHaveCount(0);
      await expect(results.getByRole("button", { name: "Load more matches" })).toBeEnabled();
      await expect(results.getByText(/No matches/)).toHaveCount(0);
    },
  },
];
