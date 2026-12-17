import { ACCOUNT, SPARE } from "./accounts.mjs";
import { standardWorld } from "./shared.mjs";

const maskHubUrl = (page) => page.locator(".settings-code-pill");

export const accessKeysScenes = [
  {
    name: "settings-access-keys",
    route: "settings",
    description: "Settings dialog on the Access keys tab showing active scoped keys and collapsed revoked keys.",
    viewports: ["desktop", "narrow"],
    setup: async (sim) => {
      const world = await standardWorld(sim);
      await sim.addAccount(SPARE);
      await sim.client.issueToken({
        name: "Webhook reader",
        accounts: [ACCOUNT.id],
        scopes: ["read", "media"],
      });
      await sim.client.issueToken({
        name: "OpenClaw agent",
        accounts: ["*"],
        scopes: ["read", "media", "send", "read-state", "login"],
        expiresAt: Math.floor(Date.now() / 1000) + 90 * 24 * 60 * 60,
      });
      const oldKey = await sim.client.issueToken({
        name: "Old cron script",
        accounts: [ACCOUNT.id],
        scopes: ["read"],
      });
      await sim.client.revokeToken(oldKey.grant.id);
      return world;
    },
    target: () => ({ account: ACCOUNT.id }),
    ready: async ({ page, expect }) => {
      await expect(page.getByRole("heading", { name: "Settings" })).toBeVisible();
    },
    actions: async ({ page, expect }) => {
      await page.getByRole("tab", { name: /^Access keys/ }).click();
      await expect(page.getByText("Webhook reader")).toBeVisible();
      await expect(page.getByText("OpenClaw agent")).toBeVisible();
      await expect(page.getByRole("button", { name: /Show revoked & expired keys \(1\)/ })).toBeVisible();
    },
    mask: (page) => [maskHubUrl(page), page.locator(".access-key-prefix"), page.locator(".access-key-meta-line")],
  },
  {
    name: "settings-access-keys-create",
    route: "settings",
    description: "Create scoped access key form with account picker, permission presets, and account admin notice.",
    viewports: ["desktop"],
    setup: async (sim) => {
      const world = await standardWorld(sim);
      await sim.addAccount(SPARE);
      return world;
    },
    target: () => ({ account: ACCOUNT.id }),
    ready: async ({ page, expect }) => {
      await expect(page.getByRole("heading", { name: "Settings" })).toBeVisible();
    },
    actions: async ({ page, expect }) => {
      await page.getByRole("tab", { name: /^Access keys/ }).click();
      await page.getByRole("button", { name: "New access key" }).click();
      await page.getByLabel("Name").fill("Daily digest");
      await page.getByRole("button", { name: "Agent (read + send)" }).click();
      await page.getByRole("checkbox", { name: /Account admin/ }).check();
      await expect(page.getByText("Account admin includes all non-owner permissions")).toBeVisible();
    },
    mask: (page) => [maskHubUrl(page)],
  },
  {
    name: "settings-access-keys-reveal",
    route: "settings",
    description: "One-time reveal card after creating a scoped access key with masked secret and wx CLI snippet.",
    viewports: ["desktop"],
    setup: standardWorld,
    target: () => ({ account: ACCOUNT.id }),
    ready: async ({ page, expect }) => {
      await expect(page.getByRole("heading", { name: "Settings" })).toBeVisible();
    },
    actions: async ({ page, expect }) => {
      await page.getByRole("tab", { name: /^Access keys/ }).click();
      await page.getByRole("button", { name: "New access key" }).click();
      await page.getByLabel("Name").fill("Webhook reader");
      await page.getByRole("button", { name: "Read & media" }).click();
      await page.getByRole("button", { name: "Create access key" }).click();
      await expect(page.getByRole("button", { name: "Copy key" })).toBeVisible();
      await expect(page.locator(".access-key-snippet-code")).toBeVisible();
    },
    mask: (page) => [
      maskHubUrl(page),
      page.locator(".access-key-secret-input-row input"),
      page.locator(".access-key-snippet-code"),
      page.locator(".access-key-prefix"),
      page.locator(".access-key-meta-line"),
    ],
  },
  {
    name: "settings-access-keys-non-owner",
    route: "settings",
    description: "Access keys tab for a non-owner session showing the current scoped key and owner requirement notice.",
    viewports: ["desktop"],
    setup: standardWorld,
    prepare: async ({ page }) => {
      await page.route(/\/v1\/status(?:\?.*)?$/, async (route) => {
        const response = await route.fetch();
        const body = await response.json();
        body.auth = {
          kind: "scoped",
          canManageTokens: false,
          tokenId: "tok-scene-scoped",
          tokenName: "Read-only monitor",
          accounts: [ACCOUNT.id],
          scopes: ["read"],
        };
        await route.fulfill({ response, json: body });
      });
    },
    target: () => ({ account: ACCOUNT.id }),
    ready: async ({ page, expect }) => {
      await expect(page.getByRole("heading", { name: "Settings" })).toBeVisible();
    },
    actions: async ({ page, expect }) => {
      await page.getByRole("tab", { name: /^Access keys/ }).click();
      await expect(page.getByText("Read-only monitor")).toBeVisible();
      await expect(page.getByText("Owner access key required")).toBeVisible();
    },
    mask: (page) => [maskHubUrl(page)],
  },
];
