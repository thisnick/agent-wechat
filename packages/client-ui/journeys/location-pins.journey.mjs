import { ACCOUNT } from "../scenes/accounts.mjs";
import { locationScenes } from "../scenes/location-scenes.mjs";
import { standardWorld } from "../scenes/scenes.mjs";

const pins = locationScenes.find((scene) => scene.name === "location-pins");
const PLACE = "Example Tower";

/** The coordinates a map link searches for. */
const linkQuery = async (link) => new URL(await link.getAttribute("href")).searchParams.get("query");

/** Shows the seeded favorite `id` as a saved location in mainland China. */
async function routeFavoriteLocation(page, id) {
  const asLocation = (item) =>
    String(item.id) !== id
      ? item
      : {
          ...item,
          type: "location",
          title: PLACE,
          description: "1 Example Road, Shanghai",
          text: null,
          items: [],
          location: {
            poiName: PLACE,
            label: "1 Example Road, Shanghai",
            latitude: 31.177428,
            longitude: 121.527211,
            wechatLatitude: 31.175304,
            wechatLongitude: 121.531542,
          },
        };
  await page.route(/\/v1\/accounts\/[^/]+\/favorites(?:\/\d+)?(?:\?.*)?$/, async (route) => {
    if (route.request().method() !== "GET") return route.fallback();
    const response = await route.fetch();
    const body = await response.json();
    return route.fulfill({ response, json: body.items && !body.id ? { ...body, items: body.items.map(asLocation) } : asLocation(body) });
  });
}

export default {
  description: "Location pins show WGS-84 coordinates, which can be copied, while their map links keep WeChat's own numbers. Favorites work the same way.",
  viewport: "desktop",
  setup: async (sim) => {
    const world = await standardWorld(sim);
    const { items } = await sim.seedFavorites();
    return { ...world, savedPlace: String(items.find((item) => item.type === "note").id) };
  },
  route: "chat",
  target: (world) => ({ account: ACCOUNT.id, thread: world.group }),
  prepare: async ({ page, world }) => {
    await page.context().grantPermissions(["clipboard-read", "clipboard-write"]);
    await pins.prepare({ page, world });
    await routeFavoriteLocation(page, world.savedPlace);
  },
  ready: pins.ready,
  run: async ({ page, expect, video }) => {
    const card = (name) => page.locator(".location-card").filter({ hasText: name });
    const received = card(PLACE);
    const sent = card("Ferry Building");

    await video.chapter("Location pins in a chat", "One received in Shanghai, one sent in San Francisco");
    await video.caption("Coordinates are shown in WGS-84, the system GPS uses");
    await video.pause(2000);
    await received.locator(".location-footnote").hover();
    const hint = await received.locator(".location-footnote").getAttribute("title");
    await video.caption(`Hover text: “${hint}”`);
    await video.pause(2600);

    await video.caption("The copy button copies the WGS-84 coordinates");
    await received.getByRole("button", { name: "Copy coordinates" }).click();
    await expect(received.getByText("Copied")).toBeVisible();
    const copied = await page.evaluate(() => navigator.clipboard.readText());
    expect(copied).toBe("31.177428, 121.527211");
    await video.caption(`Copied: ${copied}`);
    await video.pause(1800);

    const pin = received.locator(".location-pin-target");
    await pin.hover();
    const target = await linkQuery(pin);
    expect(target).toBe("31.175304, 121.531542");
    await video.caption(`In mainland China, “View pin” opens Google Maps at WeChat’s own numbers: ${target}`);
    await video.pause(2800);

    const sentPin = sent.locator(".location-pin-target");
    await sentPin.hover();
    await video.caption(`Elsewhere the two are the same: ${await linkQuery(sentPin)}`);
    await video.pause(2200);
    await video.caption(null);

    await video.chapter("The same place in Favorites", "Shown and linked the same way");
    await page.getByRole("button", { name: "Favorites", exact: true }).click();
    await page.locator(".fav-items-section").getByText(PLACE).first().click();
    const saved = page.locator(".fav-location-card");
    await expect(saved.getByText("31.177428, 121.527211")).toBeVisible();
    const link = saved.getByRole("link", { name: "View pin" });
    await link.hover();
    const savedTarget = await linkQuery(link);
    expect(savedTarget).toContain("31.175304, 121.531542");
    await video.caption(`“View pin” searches Google Maps for: ${savedTarget}`);
    await video.pause(2800);
  },
};
