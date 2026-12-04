import { ACCOUNT } from "./accounts.mjs";
import { FIXED_TIME, row, standardWorld } from "./shared.mjs";

// Synthetic request conversations for visual review; never contact the live service.
const requestSceneRows = [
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
async function prepareContactScenes({ page }) {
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
  await page.route("**/v1/accounts/*/search/contacts", route => route.fulfill({ json: { displayName: "avery.example", recipientRef: "scene-only-reference", expiresAt: 1700001400, source: "wechat", request: null, contactId: null } }));
}

export const contactScenes = [
  {
    name: "group-add-members",
    route: "info",
    description: "Add members dialog in group settings listing only saved contacts not already in the group.",
    viewports: ["desktop", "narrow"],
    setup: standardWorld,
    target: (world) => ({ account: ACCOUNT.id, thread: world.group }),
    prepare: async ({ page }) => {
      await page.route(/\/v1\/accounts\/[^/]+\/contacts(?:\?.*)?$/, async (route) => {
        const response = await route.fetch();
        if (!response.ok()) return route.fulfill({ response });
        const payload = await response.json();
        const extra = [
          { id: "sim_sara", username: "sim_sara", displayName: "Sara Lin", nickname: "Sara Lin", remark: null, alias: "sara.lin", relation: "friend" },
          { id: "sim_outsider", username: "sim_outsider", displayName: "Jordan Outsider", nickname: "Jordan Outsider", remark: null, alias: null, relation: "non_contact" },
          { id: "sim_history", username: "sim_history", displayName: "Taylor History", nickname: "Taylor History", remark: null, alias: null, relation: "unknown" },
          {
            id: "gh_scene_news",
            username: "gh_scene_news",
            displayName: "Daily Digest",
            nickname: "Daily Digest",
            remark: null,
            alias: null,
            relation: "friend",
            classification: {
              category: "business",
              namespace: "wechat",
              businessKind: "official_account",
              businessType: 0,
              openIm: null,
            },
          },
          {
            id: "work@openim",
            username: "work@openim",
            displayName: "Work Peer",
            nickname: "Work Peer",
            remark: null,
            alias: null,
            relation: "friend",
            classification: {
              category: "openim",
              namespace: "openim",
              businessKind: null,
              businessType: null,
              openIm: null,
            },
          },
        ];
        payload.items = [...(payload.items ?? []), ...extra];
        await route.fulfill({ response, json: payload });
      });
    },
    ready: async ({ page, expect }) => {
      await expect(page.getByRole("complementary", { name: "Conversation details" })).toBeVisible();
      await expect(page.getByRole("button", { name: "Details for Mei Chen", exact: true })).toBeVisible();
    },
    actions: async ({ page, expect }) => {
      const details = page.getByRole("complementary", { name: "Conversation details" });
      const add = details.getByRole("button", { name: "Add", exact: true });
      await expect(add).toBeEnabled();
      await details.evaluate((el) => { el.scrollTop = el.scrollHeight; });
      expect(await details.evaluate((el) => {
        const peer = el.querySelector(".peer-id");
        return Boolean(peer && peer.getBoundingClientRect().bottom <= el.getBoundingClientRect().top);
      })).toBe(true);
      await add.click();
      const dialog = page.getByRole("dialog", { name: "Add members" });
      await expect(dialog).toBeVisible();
      await expect(dialog.getByLabel("Select Sara Lin")).toBeVisible();
      for (const excluded of ["Jordan Outsider", "Taylor History", "Daily Digest", "Work Peer", "Mei Chen", "Daniel Park"]) {
        await expect(dialog.getByText(excluded, { exact: true })).toHaveCount(0);
      }
      const search = dialog.getByRole("textbox", { name: "Find group contacts" });
      await search.fill("sara.lin");
      await expect(dialog.getByLabel("Select Sara Lin")).toBeVisible();
      await search.fill("");
    },
  },
  {
    name: "group-member-card",
    route: "info",
    description: "Group member rows open the shared contact card for saved friends, uncached members and actionable requests.",
    viewports: ["desktop"],
    setup: standardWorld,
    target: (world) => ({ account: ACCOUNT.id, thread: world.group }),
    prepare: async ({ page }) => {
      const staleAlexRequest = {
        id: "fr_scene_alex",
        peerId: "sim_alex",
        displayName: "Alex Rivera",
        direction: "incoming",
        message: "Old expired request.",
        updatedAt: 1700000100,
        version: "scene-stale-v1",
        isContact: false,
        actionable: false,
        attention: false,
        state: "request_received",
        history: [
          {
            serverId: "120",
            message: "Old expired request.",
            createdAt: 1700000100,
            direction: "incoming",
          },
        ],
      };
      const freshAlexRequest = {
        id: "fr_scene_alex_fresh",
        peerId: "sim_alex",
        displayName: "Alex Rivera",
        direction: "incoming",
        message: "New request from group.",
        updatedAt: 1700001500,
        version: "scene-fresh-v1",
        isContact: false,
        actionable: true,
        attention: true,
        state: "request_received",
        history: [
          {
            serverId: "125",
            message: "New request from group.",
            createdAt: 1700001500,
            direction: "incoming",
          },
        ],
      };
      const allRequests = [...requestSceneRows, staleAlexRequest];
      await page.route("**/v1/accounts/*/contact-requests*", (route) =>
        route.request().method() === "GET"
          ? route.fulfill({
              json: {
                items: allRequests,
                nextCursor: null,
                pendingIncomingCount: 1,
                sourceGeneration: "scene",
                coverage: {},
                asOfEventCursor: "0",
              },
            })
          : route.continue(),
      );
      const searchQueries = [];
      await page.route("**/v1/accounts/*/search/contacts", route => {
        const body = route.request().postDataJSON();
        const attempt = searchQueries.push(body?.query);
        if (attempt === 1) {
          // Stale non-actionable request with no recipientRef keeps the requestUnavailable error.
          return route.fulfill({ json: { displayName: body?.query ?? "alex.rivera", recipientRef: null, expiresAt: null, source: "wechat", request: staleAlexRequest, contactId: null } });
        }
        if (attempt === 2) {
          // Newly arrived actionable request opens request review with Accept request.
          return route.fulfill({ json: { displayName: body?.query ?? "alex.rivera", recipientRef: null, expiresAt: null, source: "wechat", request: freshAlexRequest, contactId: null } });
        }
        // Stale non-actionable request with a fresh recipientRef opens discovery so the user can send a new request.
        return route.fulfill({ json: { displayName: body?.query ?? "alex.rivera", recipientRef: "scene-alex-ref", expiresAt: 1700001400, source: "wechat", request: staleAlexRequest, contactId: null } });
      });
      // sim_alex is intentionally absent from /contacts to verify the member-metadata fallback (savedContact === undefined).
      const extraMembers = [
        { id: "sim_alex", username: "sim_alex", displayName: "Alex Rivera", roomDisplayName: "Alex (guest)", nickname: "Alex Rivera", alias: "alex.rivera", mentionName: "Alex (guest)" },
        { id: "sim_casey", username: "sim_casey", displayName: "Casey Morgan", roomDisplayName: null, nickname: "Casey Morgan", alias: null, mentionName: "Casey Morgan" },
      ];
      await page.route(/\/v1\/accounts\/[^/]+\/groups\/[^/]+\/members(?:\?.*)?$/, async (route) => {
        const response = await route.fetch();
        if (!response.ok()) return route.fulfill({ response });
        const payload = await response.json();
        payload.items = [...(payload.items ?? []), ...extraMembers];
        await route.fulfill({ response, json: payload });
      });
      page._sceneSearchQueries = searchQueries;
    },
    ready: async ({ page, expect }) => {
      await expect(page.getByRole("complementary", { name: "Conversation details" })).toBeVisible();
      await expect(page.getByRole("button", { name: "Details for Mei Chen", exact: true })).toBeVisible();
      await expect(page.getByRole("button", { name: "Details for Alex (guest)", exact: true })).toBeVisible();
      await expect(page.getByRole("button", { name: "Details for Casey Morgan", exact: true })).toBeVisible();
    },
    actions: async ({ page, expect }) => {
      const details = page.getByRole("complementary", { name: "Conversation details" });
      await expect(details.getByRole("button", { name: "Add", exact: true })).toBeEnabled();
      await expect(details.locator("button.member-button").filter({ hasText: "(you)" })).toHaveCount(0);

      // Uncached non-friend member with a stale non-actionable request opens the contact card with member metadata.
      await details.getByRole("button", { name: "Details for Alex (guest)", exact: true }).click();
      const card = page.getByRole("dialog", { name: "Contact details" });
      await expect(card).toBeVisible();
      await expect(card.getByRole("heading", { name: "Alex Rivera", exact: true })).toBeVisible();
      await expect(card.getByText("WeChat ID: alex.rivera", { exact: true })).toBeVisible();
      await expect(card.locator(".contact-detail-identity p")).toHaveCount(1);
      await expect(card.getByRole("button", { name: "Message", exact: true })).toHaveCount(0);
      await expect(card.getByRole("button", { name: "Share card…", exact: true })).toHaveCount(0);
      await expect(card.getByRole("button", { name: "Add contact", exact: true })).toBeVisible();
      await expect(card.getByRole("radio")).toHaveCount(0);
      // 1) Stale request without recipientRef stays on the card and shows requestUnavailable.
      await card.getByRole("button", { name: "Add contact", exact: true }).click();
      await expect(card.getByText("This result has no friend-request reference. Search again to try adding this person.")).toBeVisible();
      // 2) Newly arrived actionable request switches to request review.
      await card.getByRole("button", { name: "Add contact", exact: true }).click();
      await expect(card.locator(".contact-latest-request")).toContainText("New request from group.");
      await expect(card.getByRole("button", { name: "Accept request", exact: true })).toBeVisible();
      await card.getByRole("button", { name: "Close", exact: true }).click();
      await expect(card).toHaveCount(0);
      // 3) Stale request with recipientRef opens discovery to send a request.
      await details.getByRole("button", { name: "Details for Alex (guest)", exact: true }).click();
      await expect(card).toBeVisible();
      await card.getByRole("button", { name: "Add contact", exact: true }).click();
      await expect(card.getByRole("textbox", { name: "Friend request message" })).toBeVisible();
      await expect(card.getByRole("button", { name: "Send request", exact: true })).toBeDisabled();
      expect(page._sceneSearchQueries).toEqual(["alex.rivera", "alex.rivera", "alex.rivera"]);
      await card.getByRole("button", { name: "Close", exact: true }).click();
      await expect(card).toHaveCount(0);

      // Non-friend member with an actionable incoming request opens the request review card.
      await details.getByRole("button", { name: "Details for Casey Morgan", exact: true }).click();
      await expect(card).toBeVisible();
      await expect(card.locator(".contact-latest-request")).toContainText("Hello, we met at the book club.");
      await expect(card.getByRole("button", { name: "Accept request", exact: true })).toBeVisible();
      await card.getByRole("button", { name: "Close", exact: true }).click();
      await expect(card).toHaveCount(0);

      // Saved friend member opens the full friend card and Message closes the details panel.
      await details.getByRole("button", { name: "Details for Mei Chen", exact: true }).click();
      await expect(card).toBeVisible();
      await expect(card.getByRole("heading", { name: "Mei Chen", exact: true })).toBeVisible();
      await expect(card.getByText("Contact", { exact: true })).toBeVisible();
      await expect(card.getByRole("textbox", { name: "Remark" })).toBeVisible();
      await expect(card.getByRole("switch", { name: "Hide Their Posts", exact: true })).toBeVisible();
      await card.getByRole("button", { name: "Message", exact: true }).click();
      await expect(card).toHaveCount(0);
      await expect(page.getByRole("heading", { name: "Mei Chen", exact: true })).toBeVisible();
      await expect(page.getByRole("complementary", { name: "Conversation details" })).toHaveCount(0);

      await page.goBack();
      await expect(details.getByRole("button", { name: "Add", exact: true })).toBeEnabled();
      await expect(details.getByRole("button", { name: "Details for Mei Chen", exact: true })).toBeVisible();
      await details.evaluate((el) => { el.scrollTop = el.scrollHeight; });
      expect(await details.evaluate((el) => {
        const peer = el.querySelector(".peer-id");
        return Boolean(peer && peer.getBoundingClientRect().bottom <= el.getBoundingClientRect().top);
      })).toBe(true);
      await details.getByRole("button", { name: "Details for Mei Chen", exact: true }).click();
      await expect(card).toBeVisible();
      await expect(card.getByRole("textbox", { name: "Remark" })).toBeVisible();
    },
  },
  {
    name: "group-avatar-card",
    route: "chat",
    description: "Clicking a sender's avatar in a group chat opens their contact card without opening Conversation details.",
    viewports: ["desktop"],
    coveredBy: "group-member-card",
    setup: standardWorld,
    target: (world) => ({ account: ACCOUNT.id, thread: world.group }),
    prepare: async ({ page, world }) => {
      await page.route(/\/threads\/[^/]+\/messages(?:\?.*)?$/, async (route) => {
        const response = await route.fetch();
        if (!response.ok()) return route.fulfill({ response });
        const payload = await response.json();
        const extraMessage = {
          id: "scene-group-guest-msg",
          accountId: ACCOUNT.id,
          threadId: world.group,
          peerId: world.group,
          serverId: "990501",
          senderId: "sim_alex",
          direction: "incoming",
          type: 1,
          body: "Count me in for Saturday!",
          createdAt: "2023-11-14T12:08:00Z",
          version: "scene",
          media: [],
          projection: "official-profile",
        };
        payload.items = [extraMessage, ...(payload.items ?? [])];
        await route.fulfill({ response, json: payload });
      });
      await page.route(/\/v1\/accounts\/[^/]+\/groups\/[^/]+\/members\/sim_alex(?:\?.*)?$/, async (route) => {
        const guest = {
          id: "sim_alex",
          username: "sim_alex",
          displayName: "Alex Rivera",
          roomDisplayName: "Alex (guest)",
          nickname: "Alex Rivera",
          alias: "alex.rivera",
          mentionName: "Alex (guest)",
        };
        await route.fulfill({
          json: {
            groupId: world.group,
            username: "sim_alex",
            state: "present",
            member: guest,
            source: "cached",
          },
        });
      });
    },
    ready: async ({ page, expect }) => {
      await expect(page.getByText("Who is driving on Saturday?")).toBeVisible();
      await expect(page.getByText("Count me in for Saturday!")).toBeVisible();
      await expect(page.getByRole("complementary", { name: "Conversation details" })).toHaveCount(0);
    },
    actions: async ({ page, expect }) => {
      const conversation = page.getByRole("region", { name: "Conversation" });
      // Clicking an uncached non-friend's avatar opens their card and resolves their group member profile.
      await conversation.getByRole("button", { name: "Open contact card for sim_alex", exact: true }).click();
      const card = page.getByRole("dialog", { name: "Contact details" });
      await expect(card).toBeVisible();
      await expect(card.getByRole("heading", { name: "Alex Rivera", exact: true })).toBeVisible();
      await expect(card.getByText("WeChat ID: alex.rivera", { exact: true })).toBeVisible();
      await expect(card.getByRole("button", { name: "Add contact", exact: true })).toBeEnabled();
      await card.getByRole("button", { name: "Close", exact: true }).click();
      await expect(card).toHaveCount(0);

      // Clicking a saved friend's avatar opens their full friend contact card.
      await conversation.getByRole("button", { name: "Open contact card for Mei Chen", exact: true }).first().click();
      await expect(card).toBeVisible();
      await expect(card.getByRole("heading", { name: "Mei Chen", exact: true })).toBeVisible();
      await expect(card.getByRole("textbox", { name: "Remark" })).toBeVisible();
      await expect(card.getByRole("button", { name: "Message", exact: true })).toBeVisible();
    },
  },
  {
    name: "dm-avatar-card",
    route: "chat",
    description: "Clicking the other person's avatar in a direct message opens their contact card without opening Conversation details.",
    viewports: ["desktop"],
    coveredBy: "group-member-card",
    setup: standardWorld,
    target: (world) => ({ account: ACCOUNT.id, thread: world.mei }),
    prepare: async ({ page }) => {
      const syntheticThreads = new Map([
        [
          "gh_scene_library",
          {
            id: "gh_scene_library",
            peerId: "gh_scene_library",
            accountId: ACCOUNT.id,
            displayName: "City Library",
            unreadCount: 0,
            kind: "direct",
            readStateVersion: "0",
            history: null,
            classification: {
              category: "business",
              namespace: "wechat",
              businessKind: "official_account",
              businessType: 0,
              openIm: null,
            },
            lastMessage: {
              id: "gh_scene_library-1",
              type: 1,
              text: "New events this weekend",
              senderId: "gh_scene_library",
              senderName: "City Library",
              direction: "incoming",
              createdAt: "2023-11-14T12:05:00Z",
            },
            sceneServerId: "990601",
          },
        ],
        [
          "biz_scene_photo",
          {
            id: "biz_scene_photo",
            peerId: "biz_scene_photo",
            accountId: ACCOUNT.id,
            displayName: "Street Frames",
            unreadCount: 0,
            kind: "direct",
            readStateVersion: "0",
            history: null,
            classification: {
              category: "business",
              namespace: "wechat",
              businessKind: "photo_account",
              businessType: 1,
              openIm: null,
            },
            lastMessage: {
              id: "biz_scene_photo-1",
              type: 1,
              text: "Autumn gallery is live",
              senderId: "biz_scene_photo",
              senderName: "Street Frames",
              direction: "incoming",
              createdAt: "2023-11-14T12:04:00Z",
            },
            sceneServerId: "990602",
          },
        ],
      ]);
      const threadRow = ({ sceneServerId: _sceneServerId, ...thread }) => thread;
      await page.route(/\/threads(?:\?.*)?$/, async (route) => {
        const response = await route.fetch();
        if (!response.ok()) return route.fulfill({ response });
        const payload = await response.json();
        payload.items = [
          ...(payload.items ?? []),
          ...[...syntheticThreads.values()].map(threadRow),
        ];
        await route.fulfill({ response, json: payload });
      });
      await page.route(/\/threads\/([^/?]+)(?:\?.*)?$/, async (route) => {
        const id = decodeURIComponent(
          new URL(route.request().url()).pathname.split("/").at(-1) ?? "",
        );
        const synthetic = syntheticThreads.get(id);
        if (!synthetic) return route.fallback();
        await route.fulfill({ json: threadRow(synthetic) });
      });
      await page.route(/\/threads\/([^/?]+)\/messages(?:\?.*)?$/, async (route) => {
        const id = decodeURIComponent(
          new URL(route.request().url()).pathname.split("/").at(-2) ?? "",
        );
        const synthetic = syntheticThreads.get(id);
        if (!synthetic) return route.fallback();
        await route.fulfill({
          json: {
            items: [
              {
                id: synthetic.lastMessage.id,
                accountId: ACCOUNT.id,
                threadId: id,
                peerId: id,
                serverId: synthetic.sceneServerId,
                senderId: id,
                direction: "incoming",
                type: 1,
                body: synthetic.lastMessage.text,
                createdAt: synthetic.lastMessage.createdAt,
                version: "scene",
                media: [],
                projection: "official-profile",
              },
            ],
            nextCursor: null,
          },
        });
      });
    },
    ready: async ({ page, expect }) => {
      await expect(page.getByText("Are we still on for lunch tomorrow?")).toBeVisible();
      await expect(page.getByRole("complementary", { name: "Conversation details" })).toHaveCount(0);
    },
    actions: async ({ page, expect }) => {
      const conversation = page.getByRole("region", { name: "Conversation" });
      const card = page.getByRole("dialog", { name: "Contact details" });

      // Clicking an unfollowed Official Account's avatar shows the follow note and hides Add contact.
      await row(page, "City Library").click();
      await expect(conversation.getByText("New events this weekend")).toBeVisible();
      await conversation.getByRole("button", { name: "Open contact card for City Library", exact: true }).click();
      await expect(card).toBeVisible();
      await expect(card.getByRole("heading", { name: "City Library", exact: true })).toBeVisible();
      await expect(card.getByText("Official Account card", { exact: true })).toBeVisible();
      await expect(card.getByText("Follow Official Accounts from WeChat on your phone.", { exact: true })).toBeVisible();
      await expect(card.getByRole("button", { name: "Add contact", exact: true })).toHaveCount(0);
      await card.getByRole("button", { name: "Close", exact: true }).click();
      await expect(card).toHaveCount(0);

      // Clicking an unfollowed Photo Account's avatar resolves its businessKind from thread metadata.
      await row(page, "Street Frames").click();
      await expect(conversation.getByText("Autumn gallery is live")).toBeVisible();
      await conversation.getByRole("button", { name: "Open contact card for Street Frames", exact: true }).click();
      await expect(card).toBeVisible();
      await expect(card.getByRole("heading", { name: "Street Frames", exact: true })).toBeVisible();
      await expect(card.getByText("Photo Account card", { exact: true })).toBeVisible();
      await expect(card.getByText("Follow Official Accounts from WeChat on your phone.", { exact: true })).toHaveCount(0);
      await expect(card.getByRole("button", { name: "Add contact", exact: true })).toHaveCount(0);
      await card.getByRole("button", { name: "Close", exact: true }).click();
      await expect(card).toHaveCount(0);

      // Return to Mei Chen's DM: outgoing avatar stays non-clickable; incoming avatar opens her friend card.
      await row(page, "Mei Chen").click();
      await expect(conversation.getByText("Are we still on for lunch tomorrow?")).toBeVisible();
      await expect(conversation.getByRole("button", { name: "Open contact card for You", exact: true })).toHaveCount(0);
      await conversation.getByRole("button", { name: "Open contact card for Mei Chen", exact: true }).first().click();
      await expect(card).toBeVisible();
      await expect(card.getByRole("heading", { name: "Mei Chen", exact: true })).toBeVisible();
      await expect(card.getByRole("textbox", { name: "Remark" })).toBeVisible();
      await expect(card.getByRole("button", { name: "Message", exact: true })).toBeVisible();
    },
  },
  {
    name: "omni-progressive-search", route: "contacts",
    description: "Contacts opens prefiltered; fast contact results remain usable while message search is pending or fails.",
    viewports: ["desktop", "compact"], setup: standardWorld, target: () => ({ account: ACCOUNT.id }),
    prepare: prepareContactScenes,
    ready: async ({ page, expect }) => { await expect(row(page, "Mei Chen")).toBeVisible(); },
    actions: async ({ page, expect }) => {
      let release;
      const gate = new Promise(resolve => { release = resolve; });
      let messageStarted = false;
      await page.route("**/v1/accounts/*/messages?*", async route => {
        messageStarted = true;
        await gate;
        await route.fulfill({ status: 503, json: { error: { code: "unavailable" } } });
      });
      await page.locator(".search-trigger").click();
      const search = page.getByRole("dialog", { name: "Search everything" });
      await expect(search.getByRole("button", { name: "Friends", exact: true })).toHaveAttribute("aria-pressed", "true");
      await search.getByRole("button", { name: "All", exact: true }).click();
      await search.getByRole("combobox").fill("Mei");
      try {
        await expect.poll(() => messageStarted).toBe(true);
        await expect(search.locator("[cmdk-item]").filter({ hasText: "Mei Chen" })).toBeVisible();
      } finally { release(); }
      await expect(search.getByRole("alert")).toBeVisible();
      await expect(search.locator("[cmdk-item]").filter({ hasText: "Mei Chen" })).toBeVisible();
    },
  },
  ...["friend-requests", "friend-request-review", "omni-search", "omni-message-search", "add-contact"].map(name => ({
    name,
    route: name.startsWith("friend-request") ? "friend-requests" : "contacts",
    description: ({ "friend-requests": "Incoming and sent request history with an actionable Contacts badge.", "friend-request-review": "The shared contact card with request history, privacy choices, acceptance and local-history deletion.", "omni-search": "One search surface for saved contacts, groups, messages and request history.", "omni-message-search": "Message search limits long snippets to two lines while keeping the conversation name, original timestamp and View action visible.", "add-contact": "The shared contact card with a greeting and privacy choices before sending a friend request." })[name],
    viewports: name === "omni-message-search" ? ["desktop", "compact"] : ["desktop", "narrow", "compact"],
    setup: standardWorld,
    prepare: async ({ page }) => {
      await prepareContactScenes({ page });
      if (name === "omni-message-search") await page.route("**/v1/accounts/*/messages?*", async route => {
        const response = await route.fetch();
        const body = await response.json();
        body.items = body.items.map(message => message.body === "I booked the place near the station" ? {
          ...message, body: message.body + ". " + "We can meet there before we walk to the cafe and discuss the weekend plans together. ".repeat(8),
        } : message);
        await route.fulfill({ response, json: body });
      });
    },
    target: () => ({ account: ACCOUNT.id }),
    ready: async ({ page, expect }) => {
      if (name.startsWith("friend-request")) await expect(page.getByText("Casey Morgan", { exact: true })).toBeVisible();
      else await expect(row(page, "Mei Chen")).toBeVisible();
    },
    actions: async ({ page, expect }) => {
      if (name === "friend-request-review") {
        await page.getByRole("button", { name: "Review request", exact: true }).click();
        await expect(page.getByRole("dialog", { name: "Contact details" })).toBeVisible();
      } else if (name === "omni-search" || name === "omni-message-search" || name === "add-contact") {
        await page.locator(".search-trigger").focus();
        const search = page.getByRole("dialog", { name: "Search everything" });
        await expect(search).toBeVisible();
        if (name === "omni-message-search") {
          await search.getByRole("button", { name: "Messages", exact: true }).click();
          await search.getByRole("combobox").fill("station");
          const match = search.locator("[cmdk-item]").filter({ hasText: "I booked the place near the station" });
          await expect(match).toContainText("Mei Chen");
          await expect(match.locator("time")).toBeVisible();
          await expect(match.locator("time")).toHaveAttribute("datetime", /2023-11-14T/);
        }
        if (name === "add-contact") {
          await search.getByRole("button", { name: "Other people", exact: true }).click();
          await search.getByRole("combobox").fill("avery.example");
          await search.locator("[cmdk-item]").filter({ hasText: "Add contact" }).click();
          const add = page.getByRole("dialog", { name: "Contact details" });
          await expect(add).toBeVisible();
          await add.getByRole("textbox", { name: "Friend request message" }).fill("Hello, we met at the book club.");
        }
      }
    },
  })),
  ...[true, false].map(known => ({
    name: known ? "existing-contact-search" : "contact-search-without-reference",
    route: "contacts",
    description: known ? "A server match without a verification ticket opens the saved contact with Message." : "A server match without request material offers View and cannot send a friend request.",
    viewports: ["desktop", "compact"],
    setup: standardWorld,
    target: () => ({ account: ACCOUNT.id }),
    prepare: async ({ page }) => {
      await prepareContactScenes({ page });
      await page.route("**/v1/accounts/*/search/contacts", route => route.fulfill({ json: { displayName: "mei.example", recipientRef: null, expiresAt: 1700001400, source: "wechat", request: null, contactId: known ? "sim_mei" : null } }));
    },
    ready: async ({ page, expect }) => { await expect(row(page, "Mei Chen")).toBeVisible(); },
    actions: async ({ page, expect }) => {
      await page.locator(".search-trigger").focus();
      await page.getByRole("dialog", { name: "Search everything" }).getByRole("button", { name: "Other people", exact: true }).click();
      await page.getByRole("combobox").fill("mei.example");
      const match = page.locator("[cmdk-item]").filter({ hasText: "mei.example" });
      await expect(match).toContainText(known ? "Message" : "View");
      await expect(page.locator("[cmdk-item]").filter({ hasText: "Add contact" })).toHaveCount(0);
      if (!known) {
        await match.click();
        const dialog = page.getByRole("dialog", { name: "Contact details" });
        await expect(dialog).toContainText("This result has no friend-request reference.");
        await expect(dialog.getByRole("button", { name: "Send request", exact: true })).toHaveCount(0);
      }
    },
  })),
  {
    name: "contact-request-retry",
    route: "contacts",
    description: "A lost submission response keeps the original key and greeting until an inspected retry completes.",
    viewports: ["desktop"],
    setup: standardWorld,
    target: () => ({ account: ACCOUNT.id }),
    prepare: async ({ page }) => {
      await prepareContactScenes({ page });
      const attempts = [];
      let sent = false;
      const sentRow = {
        id: "fr_scene_sent",
        peerId: "opaque_alias@stranger",
        displayName: "opaque_alias@stranger",
        direction: "outgoing",
        message: "Hello, we met at the book club.",
        updatedAt: 1700000800,
        version: "scene-sent-v1",
        isContact: false,
        actionable: false,
        attention: false,
        state: "request_sent",
        history: [
          {
            serverId: "0",
            message: "Hello, we met at the book club.",
            createdAt: 1700000800,
            direction: "outgoing",
          },
        ],
      };
      await page.route("**/v1/accounts/*/search/contacts", route => route.fulfill({ json: { displayName: "avery.example", recipientRef: "scene-only-reference", expiresAt: 1700001400, source: "wechat", request: sent ? sentRow : null, contactId: null } }));
      await page.route("**/v1/accounts/*/contact-mutations/by-idempotency-key?*", route => route.fulfill({ status: 404, json: { error: { code: "not_found" } } }));
      await page.route("**/v1/accounts/*/contact-requests", async route => {
        if (route.request().method() !== "POST") {
          return route.fulfill({
            json: {
              items: [...requestSceneRows, ...(sent ? [sentRow] : [])],
              nextCursor: null,
              pendingIncomingCount: 1,
              sourceGeneration: "scene",
              coverage: {},
              asOfEventCursor: "0",
            },
          });
        }
        if (route.request().postDataJSON().privacy?.hideMyPosts !== true) throw Error("Send omitted the chosen privacy");
        attempts.push({ key: route.request().headers()["idempotency-key"], body: route.request().postData() });
        if (attempts.length === 1) return route.abort("failed");
        if (attempts.length !== 2 || JSON.stringify(attempts[0]) !== JSON.stringify(attempts[1])) throw Error("Request retry changed its original intent");
        sent = true;
        return route.fulfill({
          status: 202,
          json: {
            id: "scene-send",
            accountId: ACCOUNT.id,
            kind: "contact_mutation",
            state: "succeeded",
            result: {
              action: "send_request",
              remoteOutcome: "accepted",
              profileProjection: "complete",
            },
            createdAt: FIXED_TIME,
            updatedAt: FIXED_TIME,
          },
        });
      });
    },
    ready: async ({ page, expect }) => { await expect(row(page, "Mei Chen")).toBeVisible(); },
    actions: async ({ page, expect }) => {
      await page.locator(".search-trigger").focus();
      await page.getByRole("dialog", { name: "Search everything" }).getByRole("button", { name: "Other people", exact: true }).click();
      await page.getByRole("combobox").fill("avery.example");
      await page.locator("[cmdk-item]").filter({ hasText: "Add contact" }).click();
      const dialog = page.getByRole("dialog", { name: "Contact details" });
      await dialog.getByRole("textbox", { name: "Friend request message" }).fill("Hello, we met at the book club.");
      await dialog.getByRole("switch", { name: "Hide My Posts", exact: true }).check();
      await dialog.getByRole("button", { name: "Send request", exact: true }).click();
      await expect(dialog.getByRole("alert")).toBeVisible();
      await expect(dialog.getByRole("button", { name: "Send request", exact: true })).toHaveCount(0);
      await dialog.getByRole("button", { name: "Check status", exact: true }).click();
      await dialog.getByRole("button", { name: "Retry original request", exact: true }).click();
      await expect(dialog.getByText("Request sent", { exact: true })).toBeVisible();
      await dialog.getByRole("button", { name: "Close", exact: true }).last().click();
      await expect(page.getByRole("combobox")).toHaveValue("avery.example");
      const sentResult = page.locator("[cmdk-item]").filter({ hasText: "Request sent" });
      await expect(sentResult).toContainText("View");
      await expect(page.locator("[cmdk-item]").filter({ hasText: "Add contact" })).toHaveCount(0);
      await sentResult.click();
      await expect(page.getByRole("dialog", { name: "Contact details" })).toBeVisible();
    },
  },
  ...["omni-section-pagination", "omni-pagination-query-change"].map(name => ({
    name, route: "contacts",
    description: "Each search section loads its own cursor, keeps earlier results on retry, deduplicates pages and shows message timestamps; query changes discard late pages.",
    viewports: ["desktop", "compact"], setup: standardWorld, target: () => ({ account: ACCOUNT.id }),
    prepare: prepareContactScenes,
    ready: async ({ page, expect }) => { await expect(row(page, "Mei Chen")).toBeVisible(); },
    actions: async ({ page, expect }) => {
      const reads = [];
      let releaseMessages, releaseStale;
      const messageGate = new Promise(resolve => { releaseMessages = resolve; });
      const staleGate = new Promise(resolve => { releaseStale = resolve; });
      let groupRetries = 0, messagePages = 0, stalePages = 0;
      const person = (id, relation, displayName) => ({ id, username: id, displayName, relation });
      const message = (id, body, createdAt) => ({ id, accountId: ACCOUNT.id, threadId: "sim_mei", body, createdAt, serverId: "123" });
      await page.route(/\/v1\/accounts\/[^/]+\/(contacts|groups|messages)\?.*/, async route => {
        const url = new URL(route.request().url()), query = url.searchParams.get("query"), cursor = url.searchParams.get("cursor");
        if (query !== "needle" && query !== "fresh") return route.continue();
        const resource = url.pathname.split("/").at(-1), relation = url.searchParams.get("relation");
        reads.push({ resource, relation, cursor, query });
        let items = [], nextCursor = null;
        if (query === "fresh") {
          if (resource === "messages") items = [message("fresh", "Fresh query result", null)];
        } else if (resource === "contacts" && relation === "friend") {
          items = [person("friend-one", "friend", "Needle Friend One")];
          if (cursor) { expect(cursor).toBe("friends-next"); items.push(person("friend-two", "friend", "Needle Friend Two")); }
          else nextCursor = "friends-next";
        } else if (resource === "contacts" && relation === "non_contact") {
          items = [person("other-one", "non_contact", "Needle Person One")];
        } else if (resource === "contacts" && relation === "unknown") {
          if (cursor) { expect(cursor).toBe("unknown-next"); items = [person("other-three", "unknown", "Needle Person Three")]; }
          else { items = [person("other-two", "unknown", "Needle Person Two")]; nextCursor = "unknown-next"; }
        } else if (resource === "groups") {
          items = [{ id: "needle-one@chatroom", displayName: "Needle Group One" }];
          if (cursor) {
            expect(cursor).toBe("groups-next");
            if (++groupRetries === 1) return route.fulfill({ status: 503, json: { error: { code: "unavailable" } } });
            items = [{ id: "needle-two@chatroom", displayName: "Needle Group Two" }];
          } else nextCursor = "groups-next";
        } else if (resource === "messages") {
          if (cursor === "messages-next") {
            messagePages++;
            await messageGate;
            items = [message("message-one", "First message match", "2023-11-14T20:03:00Z"), message("message-two", "Second message match", "1700000000"), message("message-no-time", "Message with no timestamp", null)];
            nextCursor = "messages-third";
          } else if (cursor === "messages-third") {
            stalePages++;
            await staleGate;
            items = [message("stale", "Stale page must disappear", null)];
          } else {
            expect(cursor).toBeNull();
            items = [message("message-one", "First message match", "2023-11-14T20:03:00Z")]; nextCursor = "messages-next";
          }
        }
        await route.fulfill({ json: { items, nextCursor } });
      });
      try {
        await page.locator(".search-trigger").click();
        const search = page.getByRole("dialog", { name: "Search everything" });
        await expect(search.getByRole("button", { name: "Friends", exact: true })).toHaveAttribute("aria-pressed", "true");
        await search.getByRole("button", { name: "All", exact: true }).click();
        await search.getByRole("combobox").fill("needle");
        const section = label => search.getByRole("group", { name: label, exact: true });
        const friends = section("Friends"), groups = section("Groups"), messages = section("Messages"), others = section("Other people");
        await expect(friends.locator("[cmdk-item]")).toHaveCount(1);
        await expect(groups.locator("[cmdk-item]")).toHaveCount(1);
        await expect(others.locator("[cmdk-item]")).toHaveCount(2);
        await expect(messages.locator("time")).toHaveAttribute("datetime", "2023-11-14T20:03:00.000Z");
        await expect(messages.locator("time")).toHaveText(/Nov 14, 2023.*8:03 PM/);
        const otherReads = reads.filter(read => read.resource !== "contacts").length;
        await friends.getByRole("button", { name: "Load more Friends", exact: true }).click();
        await expect(friends.locator("[cmdk-item]")).toHaveCount(2);
        await expect(friends.getByRole("button", { name: "Load more Friends", exact: true })).toHaveCount(0);
        expect(reads.filter(read => read.resource !== "contacts").length).toBe(otherReads);
        await others.getByRole("button", { name: "Load more Other people", exact: true }).click();
        await expect(others.locator("[cmdk-item]")).toHaveCount(3);
        await groups.getByRole("button", { name: "Load more Groups", exact: true }).click();
        await expect(groups.getByRole("alert")).toBeVisible();
        await expect(groups.locator("[cmdk-item]")).toHaveCount(1);
        await expect(friends.locator("[cmdk-item]")).toHaveCount(2);
        await groups.getByRole("button", { name: "Load more Groups", exact: true }).click();
        await expect(groups.locator("[cmdk-item]")).toHaveCount(2);
        await expect(groups.getByRole("alert")).toHaveCount(0);
        await messages.getByRole("button", { name: "Load more Messages", exact: true }).click();
        await expect.poll(() => messagePages).toBe(1);
        await expect(messages.getByRole("button", { name: "Load more Messages", exact: true })).toBeDisabled();
        await expect(friends.locator("[cmdk-item]")).toHaveCount(2);
        releaseMessages();
        await expect(messages.locator("[cmdk-item]")).toHaveCount(3);
        await expect(messages.locator("[cmdk-item]").filter({ hasText: "Second message match" }).locator("time")).toHaveAttribute("datetime", "2023-11-14T22:13:20.000Z");
        await expect(messages.locator("[cmdk-item]").filter({ hasText: "Message with no timestamp" }).locator("time")).toHaveCount(0);
        expect(messagePages).toBe(1);
        if (name === "omni-pagination-query-change") {
          await messages.getByRole("button", { name: "Load more Messages", exact: true }).click();
          await expect.poll(() => stalePages).toBe(1);
          await search.getByRole("combobox").fill("fresh");
          await expect(messages).toContainText("Fresh query result");
          releaseStale();
          await expect(search.locator("[cmdk-item]").filter({ hasText: "Stale page must disappear" })).toHaveCount(0);
          await expect(search.locator("[cmdk-item]").filter({ hasText: "First message match" })).toHaveCount(0);
          expect(reads.filter(read => read.query === "fresh").every(read => read.cursor === null)).toBe(true);
        }
      } finally { releaseMessages(); releaseStale(); }
    },
  })),
  ...["contact-search-saved-only", "contact-search-other-people"].map(name => ({
    name, route: "contacts",
    description: "Empty search shows saved contacts; typing adds a separate Other people section with clear source/membership labels and a separate WeChat discovery result.",
    viewports: ["desktop", "compact"], setup: standardWorld, target: () => ({ account: ACCOUNT.id }),
    prepare: async ({ page }) => {
      await prepareContactScenes({ page });
      await page.route(/\/v1\/accounts\/[^/]+\/contacts(?:\?.*)?$/, async route => {
        const response = await route.fetch();
        const body = await response.json();
        const url = new URL(route.request().url());
        const unknown = { id: "sim_mei", username: "sim_mei", displayName: "Mei Chen", relation: "unknown" };
        const nonContact = { id: "sim_outsider", username: "sim_outsider", displayName: "Mei Rivera", relation: "non_contact" };
        const relation = url.searchParams.get("relation");
        const query = url.searchParams.get("query") || "";
        if (relation === "unknown") body.items = query === "Mei" ? [unknown] : [];
        else if (relation === "non_contact") body.items = query === "Mei" ? [nonContact] : [];
        else {
          body.items = body.items.map(row => row.id === "sim_mei" ? unknown : row);
          body.items.push(nonContact);
        }
        await route.fulfill({ response, json: body });
      });
    },
    ready: async ({ page, expect }) => { await expect(row(page, "Daniel Park")).toBeVisible(); },
    actions: async ({ page, expect }) => {
      const reads = [];
      page.on("request", request => {
        const url = new URL(request.url());
        if (/\/contacts$/.test(url.pathname)) reads.push(url);
      });
      await page.locator(".search-trigger").click();
      const search = page.getByRole("dialog", { name: "Search everything" });
      for (const scope of ["Friends", "All"]) {
        await search.getByRole("button", { name: scope, exact: true }).click();
        await expect(search.locator("[cmdk-item]").filter({ hasText: "Daniel Park" })).toContainText("Contact");
        await expect(search.locator("[cmdk-item]").filter({ hasText: "Mei Chen" })).toHaveCount(0);
        await expect(search.locator("[cmdk-item]").filter({ hasText: "Mei Rivera" })).toHaveCount(0);
      }
      expect(reads.length).toBeGreaterThan(0);
      expect(reads.every(url => url.searchParams.get("relation") === "friend")).toBe(true);
      await search.getByRole("combobox").fill("Mei");
      const otherPeople = search.getByRole("group", { name: "Other people", exact: true });
      const unknown = otherPeople.locator("[cmdk-item]").filter({ hasText: "Mei Chen" });
      const nonContact = otherPeople.locator("[cmdk-item]").filter({ hasText: "Mei Rivera" });
      await expect(unknown).toContainText("From local history");
      await expect(nonContact).toContainText("Not friends yet");
      await expect(unknown.getByRole("button", { name: "Message", exact: true })).toHaveCount(0);
      await expect(nonContact.getByRole("button", { name: "Message", exact: true })).toHaveCount(0);
      expect(new Set(reads.map(url => url.searchParams.get("relation")))).toEqual(new Set(["friend", "non_contact", "unknown"]));
      await unknown.getByRole("button", { name: "Details for Mei Chen", exact: true }).click();
      const cachedCard = page.getByRole("dialog", { name: "Contact details" });
      await expect(cachedCard.getByRole("button", { name: "Add contact", exact: true })).toBeVisible();
      await expect(cachedCard.getByRole("button", { name: "Message", exact: true })).toHaveCount(0);
      await expect(cachedCard.getByRole("button", { name: "Share card…", exact: true })).toHaveCount(0);
      await expect(cachedCard.getByRole("radio")).toHaveCount(0);
      await cachedCard.getByRole("button", { name: "Close", exact: true }).click();
      await expect(otherPeople).toBeVisible();
      await search.getByRole("button", { name: "Friends", exact: true }).click();
      await expect(otherPeople).toHaveCount(0);
      await expect(search.getByRole("group", { name: "Add someone on WeChat", exact: true })).toHaveCount(0);
      await search.getByRole("button", { name: "Other people", exact: true }).click();
      await expect(otherPeople).toBeVisible();
      await expect(search.getByRole("group", { name: "Friends", exact: true })).toHaveCount(0);
      if (name === "contact-search-other-people") return;
      await search.getByRole("combobox").fill("avery.example");
      const discovery = search.getByRole("group", { name: "Add someone on WeChat", exact: true });
      await expect(discovery.locator("[cmdk-item]")).toContainText("avery.example");
      await expect(discovery.locator("[cmdk-item]")).toContainText("Add contact");
      await expect(search).not.toContainText("On WeChat");
      await expect(search).not.toContainText("Saved contact");
      await discovery.locator("[cmdk-item]").click();
      const card = page.getByRole("dialog", { name: "Contact details" });
      await expect(card.getByRole("textbox", { name: "Friend request message" })).toBeVisible();
      await expect(card.locator(".contact-detail-identity p")).toHaveCount(0);
    },
  })),
  ...["unknown-contact", "unknown-contact-add", "non-contact"].map(name => ({
    name, route: "info",
    description: "A cached person opens from conversation details; confirmed non-contacts say Not friends yet, unknown membership has no label, and Add contact opens request review without submitting.",
    viewports: ["desktop", "compact"], setup: standardWorld,
    target: () => ({ account: ACCOUNT.id, thread: "sim_mei" }),
    prepare: async ({ page }) => {
      await prepareContactScenes({ page });
      await page.route(/\/v1\/accounts\/[^/]+\/contacts(?:\?.*)?$/, async route => {
        const response = await route.fetch();
        const body = await response.json();
        body.items = body.items.map(row => row.id === "sim_mei" ? { ...row, relation: name === "non-contact" ? "non_contact" : "unknown" } : row);
        await route.fulfill({ response, json: body });
      });
    },
    ready: async ({ page, expect }) => { await expect(page.getByRole("complementary", { name: "Conversation details" })).toBeVisible(); },
    actions: async ({ page, expect }) => {
      let submits = 0, lookups = 0, privacyReads = 0;
      page.on("request", request => {
        const path = new URL(request.url()).pathname;
        if (path.endsWith("/contact-requests") && request.method() === "POST") submits++;
        if (path.endsWith("/search/contacts")) lookups++;
        if (request.method() === "GET" && /\/contacts\/[^/]+$/.test(path)) privacyReads++;
      });
      await page.getByRole("complementary", { name: "Conversation details" }).getByRole("button", { name: "Details", exact: true }).click();
      const card = page.getByRole("dialog", { name: "Contact details" });
      await expect(card.getByText("Contact", { exact: true })).toHaveCount(0);
      await expect(card.getByText("On WeChat", { exact: true })).toHaveCount(0);
      await expect(card.locator(".contact-detail-identity p")).toHaveCount(name === "non-contact" ? 1 : 0);
      if (name === "non-contact") await expect(card.locator(".contact-detail-identity p")).toHaveText("Not friends yet");
      await expect(card.getByRole("radio")).toHaveCount(0);
      await expect(card.getByRole("button", { name: "Remove contact", exact: true })).toHaveCount(0);
      await expect(card.getByRole("button", { name: "Message", exact: true })).toHaveCount(0);
      await expect(card.getByRole("button", { name: "Share card…", exact: true })).toHaveCount(0);
      await expect(card.getByRole("button", { name: "Add contact", exact: true })).toBeVisible();
      if (name === "unknown-contact-add") {
        await card.getByRole("button", { name: "Add contact", exact: true }).click();
        await expect(card.getByRole("textbox", { name: "Friend request message" })).toBeVisible();
        await expect(card.getByRole("radio", { name: "Full access", exact: true })).toBeVisible();
        await expect(card.getByRole("button", { name: "Send request", exact: true })).toBeDisabled();
        expect(lookups).toBe(1);
      }
      expect(submits).toBe(0);
      expect(privacyReads).toBe(0);
    },
  })),
  {
    name: "contact-privacy-cached", route: "contacts",
    description: "Contact details reopen with prefetched canonical privacy and no per-contact lookup.",
    viewports: ["desktop", "compact"], setup: standardWorld, target: () => ({ account: ACCOUNT.id }),
    coveredBy: "contact-details",
    prepare: async ({ page }) => {
      await prepareContactScenes({ page });
      await page.route(/\/v1\/accounts\/[^/]+\/contacts\?/, async route => {
        const response = await route.fetch();
        const payload = await response.json();
        for (const item of payload.items ?? []) {
          if (item.id === "sim_mei") {
            item.privacy = { chatsOnly: false, hideMyPosts: false, hideTheirPosts: true };
            item.privacyVersion = "catalog-version";
          }
        }
        return route.fulfill({ response, json: payload });
      });
    },
    ready: async ({ page, expect }) => { await expect(row(page, "Mei Chen")).toBeVisible(); },
    actions: async ({ page, expect }) => {
      let points = 0;
      await page.route("**/v1/accounts/*/contacts/sim_mei", route => { points++; return route.abort(); });
      const trigger = page.getByRole("button", { name: "Details for Mei Chen", exact: true });
      const dialog = page.getByRole("dialog", { name: "Contact details" });
      for (let i = 0; i < 2; i++) {
        await trigger.focus();
        await trigger.press("Enter");
        await expect(dialog.getByRole("switch", { name: "Hide Their Posts", exact: true })).toBeChecked();
        if (i === 0) await dialog.getByRole("button", { name: "Close", exact: true }).click();
      }
      expect(points).toBe(0);
    },
  },
  ...["contact-details", "contact-details-search", "contact-privacy-unavailable", "contact-privacy-refresh", "contact-privacy-retry", "contact-privacy-syncing"].map(name => ({
    name, route: "contacts",
    description: ({ "contact-details": "A saved contact card reached from the contact list by its keyboard-accessible Details action.", "contact-details-search": "Saved-contact search offers separate Message and Details actions; Details opens the shared card.", "contact-privacy-unavailable": "A contact card omits privacy controls when the hub has no settings.", "contact-privacy-refresh": "Refreshing a contact updates the displayed name and privacy together.", "contact-privacy-retry": "An uncertain privacy save locks edits and retries only the same inspected intent.", "contact-privacy-syncing": "One accepted PATCH waits through pending canonical GETs before showing saved settings, without another mutation." })[name],
    viewports: name === "contact-privacy-retry" ? ["desktop"] : ["desktop", "compact"],
    // The same contact card as these scenes, with only switch states or a focus ring changed.
    coveredBy: { "contact-details-search": "contact-details", "contact-privacy-refresh": "contact-details", "contact-privacy-retry": "contact-privacy-saved", "contact-privacy-syncing": "contact-privacy-saved" }[name],
    setup: standardWorld, target: () => ({ account: ACCOUNT.id }),
    prepare: async ({ page }) => {
      await prepareContactScenes({ page });
      let privacy = { chatsOnly: false, hideMyPosts: false, hideTheirPosts: true };
      const attempts = [];
      let readbackReads = 0;
      let refreshed = false;
      const canRefresh = name === "contact-privacy-refresh";
      await page.route("**/v1/accounts/*/contacts/sim_mei/refresh", route => {
        if (!canRefresh || route.request().method() !== "POST") throw Error("Unexpected contact refresh");
        return route.fulfill({ status: 202, json: { id: "scene-contact-refresh", accountId: ACCOUNT.id, kind: "metadata", state: "running", createdAt: FIXED_TIME, updatedAt: FIXED_TIME } });
      });
      await page.route("**/v1/accounts/*/operations/scene-contact-refresh", route => {
        refreshed = true;
        return route.fulfill({ json: { id: "scene-contact-refresh", accountId: ACCOUNT.id, kind: "metadata", state: "succeeded", result: { recordCount: 1 }, createdAt: FIXED_TIME, updatedAt: FIXED_TIME } });
      });
      await page.route(/\/v1\/accounts\/[^/]+\/contacts\?/, async route => {
        const response = await route.fetch();
        const payload = await response.json();
        for (const item of payload.items ?? []) {
          if (item.id === "sim_mei") {
            delete item.privacy;
            delete item.privacyVersion;
            if (refreshed) {
              item.displayName = "Mei Chen (updated)";
              item.privacy = privacy;
              item.privacyVersion = "scene-privacy-v1";
            }
          }
        }
        return route.fulfill({ response, json: payload });
      });
      await page.route("**/v1/accounts/*/contacts/sim_mei", async route => {
        if (route.request().method() === "GET") {
          const contact = { id: "sim_mei", username: "sim_mei", relation: "friend" };
          if (name === "contact-privacy-unavailable" || (canRefresh && !refreshed)) return route.fulfill({ json: contact });
          if (name === "contact-privacy-syncing" && attempts.length) {
            if (++readbackReads === 1) return route.fulfill({ json: { ...contact, privacyPending: true } });
            await new Promise(resolve => setTimeout(resolve, 600));
          }
          return route.fulfill({ json: { ...contact, privacy, privacyVersion: attempts.length ? "scene-privacy-v2" : "scene-privacy-v1" } });
        }
        if (route.request().method() !== "PATCH") throw Error("Contact changes must use PATCH");
        if (name === "contact-privacy-unavailable") throw Error("Unavailable privacy must not submit a contact change");
        const body = route.request().postDataJSON();
        const expectedHide = name !== "contact-privacy-syncing";
        if (body.expectedVersion !== "scene-privacy-v1" || body.privacy.chatsOnly !== false || body.privacy.hideMyPosts !== expectedHide || body.privacy.hideTheirPosts !== expectedHide) throw Error("Privacy submission lost the selected settings or source version");
        attempts.push({ key: route.request().headers()["idempotency-key"], body: route.request().postData() });
        if (name === "contact-privacy-retry" && attempts.length === 1) return route.abort("failed");
        if (attempts.length > 1 && JSON.stringify(attempts[0]) !== JSON.stringify(attempts[1])) throw Error("Privacy retry changed its original intent");
        privacy = body.privacy;
        return route.fulfill({ status: 202, json: { id: "scene-privacy", accountId: ACCOUNT.id, kind: "contact_mutation", state: "succeeded", result: { action: "update_privacy" }, createdAt: FIXED_TIME, updatedAt: FIXED_TIME } });
      });
      await page.route("**/v1/accounts/*/contact-mutations/by-idempotency-key?*", route => route.fulfill({ status: 404, json: { error: { code: "not_found" } } }));
    },
    ready: async ({ page, expect }) => { await expect(row(page, "Mei Chen")).toBeVisible(); },
    actions: async ({ page, expect }) => {
      if (name === "contact-details-search") {
        await page.locator(".search-trigger").focus();
        const search = page.getByRole("dialog", { name: "Search everything" });
        const match = search.locator("[cmdk-item]").filter({ hasText: "Mei Chen" });
        await expect(match.getByRole("button", { name: "Message", exact: true })).toBeVisible();
        await match.getByRole("button", { name: "Details for Mei Chen", exact: true }).click();
        await expect(search).toHaveCount(0);
      } else {
        const details = page.getByRole("button", { name: "Details for Mei Chen", exact: true });
        await details.focus();
        await expect(details).toBeVisible();
        await details.press("Enter");
      }
      const dialog = page.getByRole("dialog", { name: "Contact details" });
      await expect(dialog).toBeVisible();
      await expect(dialog.getByRole("button", { name: "Message", exact: true })).toBeVisible();
      if (name === "contact-privacy-unavailable") {
        await expect(dialog.locator(".contact-detail-privacy")).toHaveCount(0);
        await expect(dialog.getByRole("alert")).toHaveCount(0);
        await expect(dialog.getByRole("button", { name: "Save privacy", exact: true })).toHaveCount(0);
        return;
      }
      if (name === "contact-privacy-refresh") {
        await dialog.locator(".contact-more summary").click();
        await dialog.getByRole("button", { name: "Refresh contact", exact: true }).click();
        await expect(dialog.getByText("Mei Chen (updated)", { exact: true })).toBeVisible();
        await dialog.locator(".contact-more summary").click();
      }
      const hideMine = dialog.getByRole("switch", { name: "Hide My Posts", exact: true });
      await expect(dialog.getByRole("switch", { name: "Hide Their Posts", exact: true })).toBeChecked();
      await expect(dialog.getByRole("button", { name: "Save privacy", exact: true })).toHaveCount(0);
      if (name === "contact-privacy-retry" || name === "contact-privacy-syncing") {
        let patchCount = 0;
        page.on("request", request => { if (request.method() === "PATCH" && new URL(request.url()).pathname.endsWith("/contacts/sim_mei")) patchCount++; });
        const status = dialog.locator(".contact-privacy-fields .contact-save-status");
        if (name === "contact-privacy-syncing") {
          // Autosaves without a button; the controls stay usable while it saves.
          await dialog.getByRole("switch", { name: "Hide Their Posts", exact: true }).uncheck();
          await expect(status).toHaveText("Saving…");
          await expect(hideMine).toBeEnabled();
          await expect(dialog.getByRole("alert")).toHaveCount(0);
        } else {
          await hideMine.check();
          await expect(status).toContainText("Not confirmed");
          await expect(dialog.locator(".contact-field-problem")).toContainText("The connection dropped while saving.");
          await dialog.getByRole("button", { name: "Close", exact: true }).click();
          const details = page.getByRole("button", { name: "Details for Mei Chen", exact: true });
          await details.focus();
          await details.press("Enter");
          await expect(hideMine).toBeChecked();
          await expect(hideMine).toBeDisabled();
          await status.getByRole("button", { name: "Check", exact: true }).click();
          await status.getByRole("button", { name: "Retry", exact: true }).click();
        }
        await expect(status).toContainText("Saved");
        await expect(dialog.locator(".contact-change-status")).toHaveCount(0);
        await expect(dialog.getByRole("button", { name: "Check status", exact: true })).toHaveCount(0);
        await expect(hideMine).toBeEnabled();
        if (name === "contact-privacy-syncing") {
          await expect(hideMine).not.toBeChecked();
          await expect(dialog.getByRole("switch", { name: "Hide Their Posts", exact: true })).not.toBeChecked();
          await expect(dialog.getByRole("alert")).toHaveCount(0);
          expect(patchCount).toBe(1);
        } else await expect(hideMine).toBeChecked();
        // "Saved" fades, leaving a quiet card.
        await expect(status).toBeEmpty({ timeout: 5_000 });
      }
    },
  })),
  {
    name: "contact-remark-saved", route: "contacts",
    description: "A remark saves through the simulator with the inspected version, shows while WeChat confirms it, then names the contact above their nickname and WeChat ID.",
    viewports: ["desktop", "compact"], setup: standardWorld, target: () => ({ account: ACCOUNT.id }),
    prepare: async ({ page }) => {
      await prepareContactScenes({ page });
      // The simulator has no custom WeChat IDs; give the friend one to show.
      await page.route(/\/v1\/accounts\/[^/]+\/contacts\?/, async route => {
        const response = await route.fetch();
        const payload = await response.json();
        for (const item of payload.items ?? []) if (item.id === "sim_mei") item.alias = "mei.chen";
        return route.fulfill({ response, json: payload });
      });
    },
    ready: async ({ page, expect }) => { await expect(row(page, "Mei Chen")).toBeVisible(); },
    actions: async ({ page, expect }) => {
      const patches = [];
      page.on("request", request => {
        if (request.method() === "PATCH" && new URL(request.url()).pathname.endsWith("/contacts/sim_mei")) patches.push(request.postDataJSON());
      });
      const details = page.getByRole("button", { name: "Details for Mei Chen", exact: true });
      await details.focus();
      await details.press("Enter");
      const dialog = page.getByRole("dialog", { name: "Contact details" });
      const field = dialog.getByRole("textbox", { name: "Remark" });
      await expect(field).toHaveValue("");
      await expect(dialog.getByText("WeChat ID: mei.chen", { exact: true })).toBeVisible();
      const hideTheirs = dialog.getByRole("switch", { name: "Hide Their Posts", exact: true });
      const remarkStatus = dialog.locator(".contact-remark .contact-save-status");
      const privacyStatus = dialog.locator(".contact-privacy-fields .contact-save-status");
      // Two changes in a row, no Save button: privacy saves first, then the remark.
      await field.fill("  Mei (book club) ");
      await hideTheirs.check();
      await expect(dialog.getByRole("button", { name: /^Save/ })).toHaveCount(0);
      await expect(dialog.getByRole("button", { name: "Message", exact: true })).toBeVisible();
      await expect(privacyStatus).toHaveText("Saving…");
      await expect(field).toBeEnabled();
      // Leaving the field saved it at once. The daemon's lookup confirms it right
      // after (the brief "Syncing with WeChat…" state), and the saved remark is trimmed.
      await expect(remarkStatus).toHaveText("Saved", { timeout: 30_000 });
      await expect(field).toHaveValue("Mei (book club)");
      await expect(dialog.getByRole("heading", { name: "Mei (book club)", exact: true })).toBeVisible();
      await expect(dialog.getByText("Nickname: Mei Chen", { exact: true })).toBeVisible();
      await expect(hideTheirs).toBeChecked();
      await expect(dialog.locator(".contact-change-status")).toHaveCount(0);
      await expect(dialog.getByRole("alert")).toHaveCount(0);
      expect(patches).toEqual([
        { privacy: { chatsOnly: false, hideMyPosts: false, hideTheirPosts: true }, expectedVersion: patches[0].expectedVersion },
        { remark: "Mei (book club)", expectedVersion: patches[1].expectedVersion },
      ]);
      await expect(remarkStatus).toBeEmpty({ timeout: 5_000 });
      await expect(privacyStatus).toBeEmpty();
    },
  },
  {
    name: "contact-privacy-saved", route: "contacts",
    description: "Moments selections survive Chats Only and save through the simulator with the original privacy version, without a status banner.",
    viewports: ["desktop", "compact"], setup: standardWorld, target: () => ({ account: ACCOUNT.id }),
    prepare: prepareContactScenes,
    ready: async ({ page, expect }) => { await expect(row(page, "Mei Chen")).toBeVisible(); },
    actions: async ({ page, expect }) => {
      const patches = [];
      page.on("request", request => {
        if (request.method() === "PATCH" && new URL(request.url()).pathname.endsWith("/contacts/sim_mei")) patches.push(request.postDataJSON());
      });
      const details = page.getByRole("button", { name: "Details for Mei Chen", exact: true });
      await details.focus();
      await details.press("Enter");
      const dialog = page.getByRole("dialog", { name: "Contact details" });
      const hideMine = dialog.getByRole("switch", { name: "Hide My Posts", exact: true });
      const status = dialog.locator(".contact-privacy-fields .contact-save-status");
      await expect(hideMine).not.toBeChecked();
      await expect(hideMine).toBeEnabled();
      // Each change saves on its own; it settles once the simulator's contact update arrives.
      const saved = async (count) => {
        await expect.poll(() => patches.length, { timeout: 15_000 }).toBe(count);
        await expect(status).toHaveText("Saved", { timeout: 30_000 });
      };
      await hideMine.check();
      await expect(status).toHaveText("Saving…");
      await saved(1);
      await dialog.getByRole("radio", { name: "Chats Only", exact: true }).check();
      await expect(hideMine).toHaveCount(0);
      await saved(2);
      await dialog.getByRole("radio", { name: "Full access", exact: true }).check();
      await expect(hideMine).toBeChecked();
      await saved(3);
      await expect(status).toBeEmpty({ timeout: 5_000 });
      await expect(dialog.getByRole("button", { name: /^Save/ })).toHaveCount(0);
      await expect(dialog.getByRole("switch", { name: "Hide Their Posts", exact: true })).not.toBeChecked();
      await expect(dialog.locator(".contact-change-status")).toHaveCount(0);
      await expect(dialog.getByRole("alert")).toHaveCount(0);
      expect(patches.map(patch => patch.privacy)).toEqual([
        { chatsOnly: false, hideMyPosts: true, hideTheirPosts: false },
        { chatsOnly: true, hideMyPosts: true, hideTheirPosts: false },
        { chatsOnly: false, hideMyPosts: true, hideTheirPosts: false },
      ]);
    },
  },
  {
    name: "friend-request-privacy-accept", route: "friend-requests",
    description: "Acceptance submits the selected privacy settings together with the exact request version.",
    viewports: ["desktop", "compact"], setup: standardWorld, target: () => ({ account: ACCOUNT.id }),
    prepare: async ({ page }) => {
      await prepareContactScenes({ page });
      let accepted = false;
      const selected = { chatsOnly: true, hideMyPosts: true, hideTheirPosts: false };
      await page.route("**/v1/accounts/*/contact-requests?*", (route) =>
        route.fulfill({
          json: {
            items: requestSceneRows.map((r) =>
              r.id === "fr_scene_casey" && accepted
                ? { ...r, isContact: true, actionable: false, version: "scene-accepted-v2" }
                : r,
            ),
            nextCursor: null,
            pendingIncomingCount: accepted ? 0 : 1,
          },
        }),
      );
      await page.route("**/v1/accounts/*/contacts/sim_casey", route => route.fulfill({ json: { privacy: selected, privacyVersion: "scene-privacy-v1" } }));
      await page.route("**/v1/accounts/*/contact-requests/fr_scene_casey/accept", route => {
        const body = route.request().postDataJSON();
        if (body.expectedVersion !== "scene-incoming-v1" || JSON.stringify(body.privacy) !== JSON.stringify({ chatsOnly: true, hideMyPosts: true, hideTheirPosts: false })) throw Error("Acceptance omitted the chosen privacy or current version");
        accepted = true;
        return route.fulfill({ status: 202, json: { id: "scene-accept", accountId: ACCOUNT.id, kind: "contact_mutation", state: "succeeded", result: { action: "accept_request" }, createdAt: FIXED_TIME, updatedAt: FIXED_TIME } });
      });
    },
    ready: async ({ page, expect }) => { await expect(page.getByText("Casey Morgan", { exact: true })).toBeVisible(); },
    actions: async ({ page, expect }) => {
      await page.getByRole("button", { name: "Review request", exact: true }).click();
      const dialog = page.getByRole("dialog", { name: "Contact details" });
      await dialog.getByRole("switch", { name: "Hide My Posts", exact: true }).check();
      await dialog.getByRole("radio", { name: "Chats Only", exact: true }).check();
      await dialog.getByRole("button", { name: "Accept request", exact: true }).click();
      await expect(dialog.locator(".contact-change-status")).toContainText("Request accepted");
      await expect(dialog.getByRole("button", { name: "Accept request", exact: true })).toHaveCount(0);
      await expect(dialog.getByRole("button", { name: "Message", exact: true })).toBeVisible();
      await expect(dialog.getByRole("radio", { name: "Chats Only", exact: true })).toBeChecked();
      await expect(dialog.getByRole("radio", { name: "Full access", exact: true })).toBeEnabled();
    },
  },
  {
    name: "contact-details-sidebar", route: "info",
    description: "A direct-conversation sidebar opens the same contact card and its checked privacy/removal actions.",
    viewports: ["desktop"], setup: standardWorld, target: () => ({ account: ACCOUNT.id, thread: "sim_mei" }),
    prepare: prepareContactScenes,
    ready: async ({ page, expect }) => { await expect(page.getByRole("complementary", { name: "Conversation details" })).toBeVisible(); },
    actions: async ({ page, expect }) => {
      await page.getByRole("complementary", { name: "Conversation details" }).getByRole("button", { name: "Details", exact: true }).click();
      const dialog = page.getByRole("dialog", { name: "Contact details" });
      const hideTheirPosts = dialog.getByRole("switch", { name: "Hide Their Posts", exact: true });
      await expect(hideTheirPosts).toBeVisible();
      await expect(hideTheirPosts).not.toBeChecked();
      await expect(dialog.getByRole("button", { name: "Message", exact: true })).toBeVisible();
      await dialog.locator(".contact-more summary").click();
      await expect(dialog.getByRole("button", { name: "Remove contact", exact: true })).toBeVisible();
    },
  },
  {
    name: "contact-details-remove", route: "contacts",
    description: "Remove contact opens a distinct confirmation that preserves chat history and recovers an uncertain result with the original key.",
    viewports: ["desktop", "compact"], setup: standardWorld, target: () => ({ account: ACCOUNT.id }),
    prepare: async ({ page }) => {
      await prepareContactScenes({ page });
      await page.route("**/v1/accounts/*/contacts/sim_mei", route => route.fulfill({ json: { privacy: { chatsOnly: false, hideMyPosts: false, hideTheirPosts: false }, privacyVersion: "scene-privacy-v1" } }));
      await page.route("**/v1/accounts/*/contact-mutations/by-idempotency-key?*", route => route.fulfill({ status: 404, json: { error: { code: "not_found" } } }));
      const attempts = [];
      await page.route("**/v1/accounts/*/contacts/sim_mei", route => {
        if (route.request().method() !== "DELETE") return route.fallback();
        attempts.push({ key: route.request().headers()["idempotency-key"], body: route.request().postData() });
        if (attempts.length === 1) return route.abort("failed");
        if (attempts.length !== 2 || JSON.stringify(attempts[0]) !== JSON.stringify(attempts[1])) throw Error("Remove contact retry changed the original intent");
        return route.fulfill({ status: 202, json: { id: "scene-remove", accountId: ACCOUNT.id, kind: "contact_mutation", state: "succeeded", result: { action: "remove_contact" }, createdAt: FIXED_TIME, updatedAt: FIXED_TIME } });
      });
    },
    ready: async ({ page, expect }) => { await expect(row(page, "Mei Chen")).toBeVisible(); },
    actions: async ({ page, expect }) => {
      const details = page.getByRole("button", { name: "Details for Mei Chen", exact: true });
      await details.focus(); await details.press("Enter");
      const card = page.getByRole("dialog", { name: "Contact details" });
      await card.locator(".contact-more summary").click();
      await card.getByRole("button", { name: "Remove contact", exact: true }).click();
      const confirmation = page.getByRole("dialog", { name: "Remove contact", exact: true });
      await expect(confirmation).toContainText("Your chat history will be kept.");
      await expect(confirmation.getByRole("button", { name: "Delete local history", exact: true })).toHaveCount(0);
      await confirmation.getByRole("button", { name: "Remove contact", exact: true }).click();
      await expect(confirmation.getByRole("alert")).toBeVisible();
      await expect(confirmation.getByRole("button", { name: "Remove contact", exact: true })).toHaveCount(0);
      await confirmation.getByRole("button", { name: "Check status", exact: true }).click();
      await confirmation.getByRole("button", { name: "Retry original request", exact: true }).click();
      await expect(confirmation.getByRole("status")).toContainText("Contact removed");
    },
  },
  {
    name: "friend-request-delete-history", route: "friend-requests",
    description: "Delete local history removes the request conversation without presenting it as a server decline.",
    viewports: ["desktop"], setup: standardWorld, target: () => ({ account: ACCOUNT.id }),
    prepare: async ({ page }) => {
      await prepareContactScenes({ page });
      await page.route("**/v1/accounts/*/contact-requests/fr_scene_casey", route => {
        if (route.request().method() !== "DELETE" || route.request().postDataJSON().expectedVersion !== "scene-incoming-v1") throw Error("History deletion lost its request version");
        return route.fulfill({ status: 202, json: { id: "scene-delete", accountId: ACCOUNT.id, kind: "contact_mutation", state: "succeeded", result: { action: "delete_request" }, createdAt: FIXED_TIME, updatedAt: FIXED_TIME } });
      });
    },
    ready: async ({ page, expect }) => { await expect(page.getByText("Casey Morgan", { exact: true })).toBeVisible(); },
    actions: async ({ page, expect }) => {
      await page.getByRole("button", { name: "Review request", exact: true }).click();
      const card = page.getByRole("dialog", { name: "Contact details" });
      await card.locator(".contact-more summary").click();
      page.once("dialog", async confirmation => {
        expect(confirmation.message()).toContain("This does not decline the request on WeChat.");
        await confirmation.accept();
      });
      await card.getByRole("button", { name: "Delete local history", exact: true }).click();
      await expect(card.getByRole("status")).toContainText("Local history deleted");
      await expect(card.getByRole("button", { name: "Accept request", exact: true })).toHaveCount(0);
    },
  },
];
