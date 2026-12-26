// Send location dialog (#1416) and Mini Program info dialog (#1404) visual review scenes.
import { ACCOUNT } from "./accounts.mjs";
import { standardWorld } from "./shared.mjs";

async function miniProgramWorld(sim) {
  const world = await standardWorld(sim);
  await sim.advance(30);
  await sim.media(world.mei, "mini_program");
  await sim.settled(world.mei, 6);
  return world;
}

export const locationAndMiniProgramScenes = [
  {
    name: "send-location-dialog",
    route: "chat",
    description: "Send location modal opened from the composer pin button with place name, optional address, coordinates, and WGS-84/GCJ-02 toggle.",
    viewports: ["desktop", "narrow"],
    setup: standardWorld,
    target: (world) => ({ account: ACCOUNT.id, thread: world.group }),
    ready: async ({ page, expect }) => {
      await expect(page.getByRole("button", { name: "Send location" })).toBeVisible();
    },
    actions: async ({ page, expect }) => {
      await page.getByRole("button", { name: "Send location" }).click();
      const dialog = page.getByRole("dialog", { name: "Send location" });
      await expect(dialog).toBeVisible();
      await dialog.getByLabel("Place name").fill("Ferry Building");
      await dialog.getByLabel(/Address/).fill("1 Ferry Building, San Francisco");
      await dialog.getByLabel("Latitude").fill("37.7955");
      await dialog.getByLabel("Longitude").fill("-122.3937");
      await expect(dialog.getByRole("button", { name: "WGS-84" })).toHaveAttribute("aria-pressed", "true");
    },
  },
  {
    name: "send-location-error",
    route: "chat",
    description: "Send location modal showing validation error when out-of-range coordinates are submitted.",
    viewports: ["desktop"],
    setup: standardWorld,
    target: (world) => ({ account: ACCOUNT.id, thread: world.group }),
    ready: async ({ page, expect }) => {
      await expect(page.getByRole("button", { name: "Send location" })).toBeVisible();
    },
    actions: async ({ page, expect }) => {
      await page.getByRole("button", { name: "Send location" }).click();
      const dialog = page.getByRole("dialog", { name: "Send location" });
      await expect(dialog).toBeVisible();
      await dialog.getByLabel("Place name").fill("Ferry Building");
      await dialog.getByLabel("Latitude").fill("99.40");
      await dialog.getByLabel("Longitude").fill("-122.3937");
      await dialog.getByRole("button", { name: "Send location" }).click();
      await expect(dialog.getByRole("alert")).toContainText("-90 to 90");
    },
  },
  {
    name: "mini-program-info",
    route: "chat",
    description: "Mini Program info dialog opened from a shared chat card showing live metadata and raw .wxapkg archive download.",
    viewports: ["desktop", "narrow"],
    setup: miniProgramWorld,
    target: (world) => ({ account: ACCOUNT.id, thread: world.mei }),
    ready: async ({ page, expect }) => {
      await expect(page.getByRole("button", { name: /Inspect Mini Program/ })).toBeVisible();
    },
    actions: async ({ page, expect }) => {
      await page.getByRole("button", { name: /Inspect Mini Program/ }).click();
      const dialog = page.getByRole("dialog", { name: "Mini Program info" });
      await expect(dialog).toBeVisible();
      await expect(dialog.getByText("wx0123456789abcdef")).toBeVisible();
      await expect(dialog.getByText("gh_0123456789ab@app")).toBeVisible();
      await expect(dialog.getByRole("button", { name: "Download .wxapkg" })).toBeEnabled();
    },
  },
];
