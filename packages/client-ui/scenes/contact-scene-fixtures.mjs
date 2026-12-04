// Request rows and API stubs shared by the contact and contact card scenes.

// Synthetic request conversations for visual review; never contact the live service.
export const requestSceneRows = [
  {
    id: "fr_scene_casey",
    peerId: "sim_casey",
    displayName: "Casey Morgan",
    direction: "incoming",
    message: "Hello, we met at the book club.",
    updatedAt: 1700000800,
    version: "scene-incoming-v1",
    isContact: false,
    actionable: true,
    attention: true,
    state: "request_received",
    history: [
      {
        serverId: "123",
        message: "Hello, we met at the book club.",
        createdAt: 1700000800,
        direction: "incoming",
      },
    ],
  },
  {
    id: "fr_scene_jordan",
    peerId: "sim_jordan",
    displayName: "Jordan Lee",
    direction: "outgoing",
    message: "Let's keep in touch.",
    updatedAt: 1700000700,
    version: "scene-outgoing-v1",
    isContact: false,
    actionable: false,
    attention: false,
    state: "request_sent",
    history: [
      {
        serverId: "0",
        message: "Let's keep in touch.",
        createdAt: 1700000700,
        direction: "outgoing",
      },
    ],
  },
];
export async function prepareContactScenes({ page }) {
  await page.route("**/v1/accounts/*/contact-requests*", (route) =>
    route.request().method() === "GET"
      ? route.fulfill({
          json: {
            items: requestSceneRows,
            nextCursor: null,
            pendingIncomingCount: 1,
            sourceGeneration: "scene",
            coverage: {},
            asOfEventCursor: "0",
          },
        })
      : route.continue(),
  );
  await page.route("**/v1/accounts/*/search/contacts", (route) =>
    route.fulfill({
      json: { displayName: "avery.example", recipientRef: "scene-only-reference", expiresAt: 1700001400, source: "wechat", request: null, contactId: null },
    }),
  );
}
