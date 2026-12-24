import { ACCOUNT } from "./accounts.mjs";
import { FIXED_TIME, standardWorld } from "./shared.mjs";

/** Shows the group as a pin received in mainland China and your own pin elsewhere. */
async function routeLocationMessages(page, world) {
  await page.route(/\/threads\/[^/]+\/messages(?:\?.*)?$/, async (route) => {
    const response = await route.fetch();
    const body = await response.json();
    const template = body.items?.[0];
    if (!template || template.threadId !== world.group) return route.fulfill({ response, json: body });
    const pin = (id, seconds, sender, location) => ({
      ...template,
      id: `scene-location-${id}`,
      serverId: String(990400 + seconds),
      type: 48,
      appMessageType: null,
      quote: null,
      link: null,
      media: [],
      summary: undefined,
      ...sender,
      body: `[Location]\n${location.name}`,
      createdAt: new Date(Date.parse(FIXED_TIME) - seconds * 1000).toISOString(),
      location: { scale: 16, mapType: "0", poiId: null, coordinateSystem: "wgs84", ...location },
    });
    const items = [
      pin(
        "sent",
        60,
        { senderId: `sim_${ACCOUNT.id}`, direction: "outgoing" },
        {
          name: "Ferry Building",
          address: "1 Ferry Building, San Francisco",
          latitude: 37.7955,
          longitude: -122.3937,
          wechatLatitude: 37.7955,
          wechatLongitude: -122.3937,
        },
      ),
      pin(
        "received",
        300,
        { senderId: "sim_daniel", direction: "incoming" },
        {
          name: "Example Tower",
          address: "1 Example Road, Shanghai",
          latitude: 31.177428,
          longitude: 121.527211,
          wechatLatitude: 31.175304,
          wechatLongitude: 121.531542,
        },
      ),
    ];
    await route.fulfill({ response, json: { ...body, items } });
  });
}

export const locationScenes = [
  {
    name: "location-pins",
    route: "chat",
    description: "Location pins in a group, one received and one sent, with their WGS-84 coordinates and map links.",
    viewports: ["desktop", "narrow"],
    setup: standardWorld,
    target: (world) => ({ account: ACCOUNT.id, thread: world.group }),
    prepare: ({ page, world }) => routeLocationMessages(page, world),
    ready: async ({ page, expect }) => {
      await expect(page.locator(".location-card")).toHaveCount(2);
      await expect(page.getByText("31.177428, 121.527211")).toBeVisible();
      // The map link has WeChat's own numbers.
      await expect(page.locator(".location-pin-target").first()).toHaveAttribute("href", /31\.175304/);
    },
  },
];
