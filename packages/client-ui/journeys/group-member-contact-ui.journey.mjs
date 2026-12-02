// Walkthrough of group member UI improvements: Add members lists only eligible
// saved contacts, and group member rows open the shared contact card.
import { ACCOUNT } from "../scenes/accounts.mjs";
import { standardWorld } from "../scenes/scenes.mjs";

export default {
  description: "Group Add members lists only saved contacts, and clicking group members opens their contact cards.",
  viewport: "desktop",
  setup: standardWorld,
  route: "info",
  target: (world) => ({ account: ACCOUNT.id, thread: world.group }),
  prepare: async ({ page }) => {
    await page.route("**/v1/accounts/*/contact-requests*", (route) =>
      route.request().method() === "GET"
        ? route.fulfill({ json: { items: [], nextCursor: null, pendingIncomingCount: 0, sourceGeneration: "journey", coverage: {}, asOfEventCursor: "0" } })
        : route.continue(),
    );
    await page.route(/\/v1\/accounts\/[^/]+\/contacts(?:\?.*)?$/, async (route) => {
      const response = await route.fetch();
      if (!response.ok()) return route.fulfill({ response });
      const payload = await response.json();
      payload.items = [
        ...(payload.items ?? []),
        { id: "sim_sara", username: "sim_sara", displayName: "Sara Lin", nickname: "Sara Lin", remark: null, alias: "sara.lin", relation: "friend" },
        { id: "sim_outsider", username: "sim_outsider", displayName: "Jordan Outsider", nickname: "Jordan Outsider", remark: null, alias: null, relation: "non_contact" },
        { id: "gh_scene_news", username: "gh_scene_news", displayName: "Daily Digest", nickname: "Daily Digest", remark: null, alias: null, relation: "friend", classification: { category: "business", namespace: "wechat", businessKind: "official_account", businessType: 0, openIm: null } },
      ];
      await route.fulfill({ response, json: payload });
    });
    await page.route(/\/v1\/accounts\/[^/]+\/groups\/[^/]+\/members(?:\?.*)?$/, async (route) => {
      const response = await route.fetch();
      if (!response.ok()) return route.fulfill({ response });
      const payload = await response.json();
      payload.items = [
        ...(payload.items ?? []),
        { id: "sim_alex", username: "sim_alex", displayName: "Alex Rivera", roomDisplayName: "Alex (guest)", nickname: "Alex Rivera", alias: "alex.rivera", mentionName: "Alex (guest)" },
      ];
      await route.fulfill({ response, json: payload });
    });
  },
  ready: async ({ page, expect }) => {
    const details = page.getByRole("complementary", { name: "Conversation details" });
    await expect(details.getByRole("button", { name: "Add", exact: true })).toBeEnabled();
    await expect(details.getByRole("button", { name: "Details for Mei Chen", exact: true })).toBeVisible();
    await expect(details.getByRole("button", { name: "Details for Alex (guest)", exact: true })).toBeVisible();
    await details.evaluate((el) => { el.scrollTop = el.scrollHeight; });
  },
  run: async ({ page, expect, video }) => {
    const details = page.getByRole("complementary", { name: "Conversation details" });

    await video.chapter("Add members", "Lists only saved contacts not already in the group");
    await video.caption("Cached non-contacts and official accounts are excluded");
    await details.getByRole("button", { name: "Add", exact: true }).click();
    const addDialog = page.getByRole("dialog", { name: "Add members" });
    await expect(addDialog.getByLabel("Select Sara Lin")).toBeVisible();
    await expect(addDialog.getByText("Jordan Outsider", { exact: true })).toHaveCount(0);
    await expect(addDialog.getByText("Daily Digest", { exact: true })).toHaveCount(0);
    await video.pause(1600);
    await video.caption(null);
    await addDialog.getByRole("button", { name: "Cancel", exact: true }).click();
    await expect(addDialog).toHaveCount(0);

    await video.chapter("Member contact cards", "Click any group member to inspect their details");
    await video.caption("Non-friend members show WeChat ID and Add contact");
    await details.getByRole("button", { name: "Details for Alex (guest)", exact: true }).click();
    const card = page.getByRole("dialog", { name: "Contact details" });
    await expect(card.getByRole("heading", { name: "Alex Rivera", exact: true })).toBeVisible();
    await expect(card.getByText("WeChat ID: alex.rivera", { exact: true })).toBeVisible();
    await video.pause(1500);
    await video.caption(null);
    await card.getByRole("button", { name: "Close", exact: true }).click();
    await expect(card).toHaveCount(0);

    await video.caption("Saved friends show remark, privacy and Message");
    await details.getByRole("button", { name: "Details for Mei Chen", exact: true }).click();
    await expect(card.getByRole("textbox", { name: "Remark" })).toBeVisible();
    await video.pause(1500);
    await video.caption(null);

    await card.getByRole("button", { name: "Message", exact: true }).click();
    await expect(card).toHaveCount(0);
    await expect(page.getByRole("heading", { name: "Mei Chen", exact: true })).toBeVisible();
    await video.pause(1200);
  },
};
