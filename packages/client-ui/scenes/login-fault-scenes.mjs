// The sign-in screen when a problem on the hub's own computer stopped the sign-in.
import { SPARE } from "./accounts.mjs";

export const loginFaultScenes = [
  {
    name: "login-too-many-open-files",
    route: "login",
    description: "Sign-in screen when the hub has too many files open to start a sign-in, saying to quit and reopen the app.",
    viewports: ["desktop", "narrow"],
    setup: async (sim) => {
      await sim.addAccount(SPARE);
      return {};
    },
    target: () => ({ account: SPARE.id }),
    prepare: async ({ page }) => {
      // A hub at its open-file limit may not serve the rest of the page either.
      await page.route(`**/v1/accounts/${SPARE.id}/auth/login`, (route) => route.fulfill({ status: 503, json: { error: { code: "too_many_open_files" } } }));
    },
    ready: async ({ page, expect }) => {
      await expect(page.getByRole("heading", { name: "Sign-in could not finish" })).toBeVisible();
      await expect(page.getByRole("alert")).toHaveText("Agent WeChat has too many files open. Quit and reopen the app.");
      await expect(page.getByRole("button", { name: "Try again" })).toBeVisible();
      await expect(page.getByRole("button", { name: "Sign in with a QR code instead" })).toHaveCount(0);
    },
  },
  {
    name: "login-local-storage-failed",
    route: "login",
    description: "Sign-in screen after a sign-in failed because the hub couldn't use its data, saying to check free disk space.",
    viewports: ["desktop", "narrow"],
    setup: async (sim) => {
      await sim.addAccount(SPARE);
      await sim.signIn(SPARE);
      await sim.signOutLocally(SPARE);
      await sim.refuseSavedLogin(SPARE, -999);
      return {};
    },
    target: () => ({ account: SPARE.id }),
    prepare: async ({ page }) => {
      // The simulator can refuse a sign-in but not fill a disk, so give its
      // failed sign-in the code a full disk leaves.
      await page.route(`**/v1/accounts/${SPARE.id}/account-operations/*`, async (route) => {
        const response = await route.fetch();
        const operation = await response.json();
        if (operation.state === "failed") operation.result = { code: "local_storage_failed", retryable: false };
        await route.fulfill({ response, json: operation });
      });
    },
    ready: async ({ page, expect }) => {
      await expect(page.getByRole("heading", { name: "Sign-in could not finish" })).toBeVisible();
      await expect(page.getByText("Agent WeChat can't read or write its data on this computer.", { exact: false })).toBeVisible();
      await expect(page.getByText("Details: local_storage_failed")).toBeVisible();
      await expect(page.getByRole("button", { name: "Sign in with a QR code instead" })).toHaveCount(0);
    },
  },
];
