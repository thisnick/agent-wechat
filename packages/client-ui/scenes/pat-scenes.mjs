import { ACCOUNT } from "./accounts.mjs";
import { FIXED_TIME, standardWorld } from "./shared.mjs";

const SELF = `sim_${ACCOUNT.id}`;

/** Shows the group as a member's text, a pat received and your own pat sent seconds ago. */
async function routePatMessages(page, world) {
  await page.route(/\/threads\/[^/]+\/messages(?:\?.*)?$/, async (route) => {
    const response = await route.fetch();
    const body = await response.json();
    const template = body.items?.[0];
    if (!template || template.threadId !== world.group) return route.fulfill({ response, json: body });
    const now = Date.parse(FIXED_TIME);
    const at = (seconds) => new Date(now - seconds * 1000).toISOString();
    const base = { ...template, quote: null, link: null, location: undefined, recall: undefined, media: [] };
    const items = [
      {
        ...base,
        id: "scene-pat-text",
        serverId: "990301",
        type: 1,
        appMessageType: null,
        senderId: "sim_daniel",
        direction: "incoming",
        body: "See everyone at noon",
        summary: undefined,
        createdAt: at(600),
      },
      {
        ...base,
        id: "scene-pat-received",
        serverId: "990302",
        type: 49,
        appMessageType: 62,
        senderId: null,
        direction: "incoming",
        body: '"Daniel Park" tickled me',
        summary: { kind: "pat", fromId: "sim_daniel", pattedId: SELF, targetsSelf: true, template: `"\${sim_daniel}" tickled me` },
        createdAt: at(300),
      },
      {
        ...base,
        id: "scene-pat-sent",
        serverId: "990303",
        type: 49,
        appMessageType: 62,
        senderId: SELF,
        direction: "outgoing",
        body: "I tickled Daniel Park",
        summary: { kind: "pat", fromId: SELF, pattedId: "sim_daniel", targetsSelf: false, template: `I tickled \${sim_daniel}` },
        createdAt: at(30),
      },
    ].reverse();
    await route.fulfill({ response, json: { ...body, items } });
  });
}

export const patScenes = [
  {
    name: "pat-lines",
    route: "chat",
    description: "Pats in a group as centred grey lines, one received and your own sent seconds ago with Recall.",
    viewports: ["desktop", "narrow"],
    setup: standardWorld,
    target: (world) => ({ account: ACCOUNT.id, thread: world.group }),
    prepare: ({ page, world }) => routePatMessages(page, world),
    ready: async ({ page, expect }) => {
      await expect(page.getByText("I tickled Daniel Park")).toBeVisible();
      await expect(page.locator(".pat-line")).toHaveCount(2);
      await expect(page.locator(".pat-line").getByRole("button", { name: "Recall" })).toHaveCount(1);
    },
  },
  {
    name: "pat-menu",
    route: "chat",
    description: "Right-clicking a member's avatar in a group offers Pat and their contact details.",
    viewports: ["desktop"],
    setup: standardWorld,
    target: (world) => ({ account: ACCOUNT.id, thread: world.group }),
    prepare: ({ page, world }) => routePatMessages(page, world),
    ready: async ({ page, expect }) => {
      await expect(page.getByText("See everyone at noon")).toBeVisible();
    },
    actions: async ({ page, expect }) => {
      await page.locator('[data-message-id="scene-pat-text"] .avatar').first().click({ button: "right" });
      await expect(page.getByRole("menu", { name: "Actions for Daniel Park" })).toBeVisible();
      await expect(page.getByRole("menuitem", { name: "Pat Daniel Park" })).toBeVisible();
      await expect(page.getByRole("menuitem", { name: "View contact details" })).toBeVisible();
    },
  },
];
