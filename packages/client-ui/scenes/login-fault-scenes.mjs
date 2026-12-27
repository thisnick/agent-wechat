// The sign-in screen when a problem on the hub's own computer stopped the sign-in.
import { SPARE } from "./accounts.mjs";
import { desktopBridge } from "./desktop.mjs";

/** An account whose saved sign-in fails with the code a full disk leaves. */
const storageFailed = {
  route: "login",
  setup: async (sim) => {
    await sim.addAccount(SPARE);
    await sim.signIn(SPARE);
    await sim.signOutLocally(SPARE);
    await sim.refuseSavedLogin(SPARE, -999);
    return {};
  },
  target: () => ({ account: SPARE.id }),
};

/** The simulator can refuse a sign-in but not fill a disk, so this changes the code of the refused one. */
async function failForStorage(page) {
  await page.route(`**/v1/accounts/${SPARE.id}/account-operations/*`, async (route) => {
    const response = await route.fetch();
    const operation = await response.json();
    if (operation.state === "failed") operation.result = { code: "local_storage_failed", retryable: false };
    await route.fulfill({ response, json: operation });
  });
}

async function expectFault({ page, expect }, text) {
  await expect(page.getByRole("heading", { name: "Sign-in could not finish" })).toBeVisible();
  await expect(page.getByRole("alert")).toHaveText(text);
  await expect(page.getByRole("button", { name: "Try again" })).toBeVisible();
  await expect(page.getByRole("button", { name: "Sign in with a QR code instead" })).toHaveCount(0);
}

export const loginFaultScenes = [
  {
    name: "login-too-many-open-files",
    route: "login",
    description: "Sign-in screen when the hub the desktop app runs has too many files open to start a sign-in, saying to quit and reopen the app.",
    viewports: ["desktop", "narrow"],
    setup: async (sim) => {
      await sim.addAccount(SPARE);
      return {};
    },
    target: () => ({ account: SPARE.id }),
    prepare: async ({ page }) => {
      await desktopBridge(page, { ownHub: true });
      await page.route(`**/v1/accounts/${SPARE.id}/auth/login`, (route) => route.fulfill({ status: 503, json: { error: { code: "too_many_open_files" } } }));
    },
    ready: (context) => expectFault(context, "Agent WeChat has too many files open. Quit and reopen the app."),
  },
  {
    ...storageFailed,
    name: "login-local-storage-failed",
    description: "Sign-in screen after a sign-in failed because the hub the desktop app runs couldn't use its data, saying to check free disk space.",
    viewports: ["desktop", "narrow"],
    prepare: async ({ page }) => {
      await desktopBridge(page, { ownHub: true });
      await failForStorage(page);
    },
    ready: async (context) => {
      await expectFault(context, "Agent WeChat can't read or write its data on this computer. Check free disk space, then quit and reopen the app.");
      await context.expect(context.page.getByText("Details: local_storage_failed")).toBeVisible();
    },
  },
  {
    ...storageFailed,
    name: "login-hub-storage-failed",
    description: "The same failure on a hub the app doesn't run, here in a browser: the text names the hub instead of this computer.",
    viewports: ["desktop"],
    coveredBy: "login-local-storage-failed",
    prepare: ({ page }) => failForStorage(page),
    ready: (context) => expectFault(context, "The hub can't read or write its data. Check free disk space on the computer it runs on, then restart the hub."),
  },
];
