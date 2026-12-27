// Scenes of the desktop app's own screens: its first screen and Desktop settings, by the state of this device's hub.
import { CRASHED_HUB_SETTINGS, LEFTOVER_HUB_SETTINGS, OFFICIAL_CONFLICT_HUB_SETTINGS, STOPPED_HUB_SETTINGS, desktopBridge } from "./desktop.mjs";

export const desktopScenes = [
  {
    name: "desktop-leftover-hub",
    route: "servers",
    description: "The desktop app's first screen when a hub left running by an earlier session holds the local port.",
    viewports: ["desktop", "narrow"],
    setup: async () => ({}),
    prepare: ({ page }) =>
      desktopBridge(page, {
        bootstrapError: LEFTOVER_HUB_SETTINGS.localHubError,
        settings: LEFTOVER_HUB_SETTINGS,
      }),
    target: () => ({}),
    ready: async ({ page, expect }) => {
      await expect(page.getByRole("heading", { name: "Welcome to AgentWechat" })).toBeVisible();
      await expect(page.getByRole("button", { name: "Stop leftover hub" })).toBeVisible();
    },
  },
  {
    name: "desktop-settings",
    route: "servers",
    description: "Desktop settings, including whether this device's hub keeps running while another hub is used.",
    viewports: ["desktop", "narrow"],
    setup: async () => ({}),
    prepare: ({ page }) =>
      desktopBridge(page, {
        bootstrapError: LEFTOVER_HUB_SETTINGS.localHubError,
        settings: LEFTOVER_HUB_SETTINGS,
      }),
    target: () => ({}),
    ready: async ({ page, expect }) => {
      await expect(page.getByRole("heading", { name: "Welcome to AgentWechat" })).toBeVisible();
    },
    actions: async ({ page, expect }) => {
      await page.getByRole("button", { name: "Desktop settings" }).click();
      await expect(page.getByRole("heading", { name: "Desktop settings" })).toBeVisible();
      await expect(page.getByRole("switch", { name: "Keep this device’s hub running" })).toBeVisible();
      await expect(page.getByRole("button", { name: "Stop leftover hub" })).toBeVisible();
    },
  },
  {
    name: "desktop-troubleshoot-crashed",
    route: "servers",
    description: "Desktop settings Troubleshoot section after this device's hub exited unexpectedly.",
    viewports: ["desktop", "narrow"],
    setup: async () => ({}),
    prepare: ({ page }) =>
      desktopBridge(page, {
        bootstrapError: CRASHED_HUB_SETTINGS.localHubError,
        settings: CRASHED_HUB_SETTINGS,
      }),
    target: () => ({}),
    ready: async ({ page, expect }) => {
      await expect(page.getByRole("heading", { name: "Welcome to AgentWechat" })).toBeVisible();
    },
    actions: async ({ page, expect }) => {
      await page.getByRole("button", { name: "Desktop settings" }).click();
      await expect(page.getByRole("region", { name: "Troubleshoot" })).toBeVisible();
      await expect(page.getByRole("button", { name: "Restart hub" })).toBeVisible();
      await expect(page.getByRole("link", { name: "Report issue" })).toBeVisible();
    },
  },
  {
    name: "desktop-troubleshoot-official-conflict",
    route: "servers",
    description: "Desktop settings Troubleshoot section when official WeChat is open on this device.",
    viewports: ["desktop", "narrow"],
    setup: async () => ({}),
    prepare: ({ page }) =>
      desktopBridge(page, {
        bootstrapError: OFFICIAL_CONFLICT_HUB_SETTINGS.localHubError,
        settings: OFFICIAL_CONFLICT_HUB_SETTINGS,
      }),
    target: () => ({}),
    ready: async ({ page, expect }) => {
      await expect(page.getByRole("heading", { name: "Welcome to AgentWechat" })).toBeVisible();
    },
    actions: async ({ page, expect }) => {
      await page.getByRole("button", { name: "Desktop settings" }).click();
      await expect(page.getByRole("region", { name: "Troubleshoot" })).toBeVisible();
      await expect(page.getByText("Official WeChat is open on this device").first()).toBeVisible();
      await expect(page.getByRole("button", { name: "Start hub" })).toBeVisible();
    },
  },
  {
    name: "desktop-troubleshoot-stopped",
    route: "servers",
    description: "Desktop settings Troubleshoot section after the user stopped this device's hub.",
    viewports: ["desktop", "narrow"],
    setup: async () => ({}),
    prepare: ({ page }) =>
      desktopBridge(page, {
        bootstrapError: null,
        settings: STOPPED_HUB_SETTINGS,
      }),
    target: () => ({}),
    ready: async ({ page, expect }) => {
      await expect(page.getByRole("heading", { name: "Welcome to AgentWechat" })).toBeVisible();
    },
    actions: async ({ page, expect }) => {
      await page.getByRole("button", { name: "Desktop settings" }).click();
      await expect(page.getByRole("region", { name: "Troubleshoot" })).toBeVisible();
      await expect(page.getByText("This device’s hub is stopped")).toBeVisible();
      await expect(page.getByRole("button", { name: "Start hub" })).toBeVisible();
    },
  },
];
