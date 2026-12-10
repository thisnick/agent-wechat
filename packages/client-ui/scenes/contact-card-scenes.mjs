import { ACCOUNT } from "./accounts.mjs";
import { requestSceneRows } from "./contact-scene-fixtures.mjs";
import { row, standardWorld } from "./shared.mjs";

export const contactCardScenes = [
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
          {
            id: "sim_outsider",
            username: "sim_outsider",
            displayName: "Jordan Outsider",
            nickname: "Jordan Outsider",
            remark: null,
            alias: null,
            relation: "non_contact",
          },
          {
            id: "sim_history",
            username: "sim_history",
            displayName: "Taylor History",
            nickname: "Taylor History",
            remark: null,
            alias: null,
            relation: "unknown",
          },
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
      await details.evaluate((el) => {
        el.scrollTop = el.scrollHeight;
      });
      expect(
        await details.evaluate((el) => {
          const header = el.querySelector(".detail-profile");
          return Boolean(header && header.getBoundingClientRect().bottom <= el.getBoundingClientRect().top);
        }),
      ).toBe(true);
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
      await page.route("**/v1/accounts/*/search/contacts", (route) => {
        const body = route.request().postDataJSON();
        const attempt = searchQueries.push(body?.query);
        if (attempt === 1) {
          // Stale non-actionable request with no recipientRef keeps the requestUnavailable error.
          return route.fulfill({
            json: {
              displayName: body?.query ?? "alex.rivera",
              recipientRef: null,
              expiresAt: null,
              source: "wechat",
              request: staleAlexRequest,
              contactId: null,
            },
          });
        }
        if (attempt === 2) {
          // Newly arrived actionable request opens request review with Accept request.
          return route.fulfill({
            json: {
              displayName: body?.query ?? "alex.rivera",
              recipientRef: null,
              expiresAt: null,
              source: "wechat",
              request: freshAlexRequest,
              contactId: null,
            },
          });
        }
        // Stale non-actionable request with a fresh recipientRef opens discovery so the user can send a new request.
        return route.fulfill({
          json: {
            displayName: body?.query ?? "alex.rivera",
            recipientRef: "scene-alex-ref",
            expiresAt: 1700001400,
            source: "wechat",
            request: staleAlexRequest,
            contactId: null,
          },
        });
      });
      // sim_alex is intentionally absent from /contacts to verify the member-metadata fallback (savedContact === undefined).
      const extraMembers = [
        {
          id: "sim_alex",
          username: "sim_alex",
          displayName: "Alex Rivera",
          roomDisplayName: "Alex (guest)",
          nickname: "Alex Rivera",
          alias: "alex.rivera",
          mentionName: "Alex (guest)",
        },
        {
          id: "sim_casey",
          username: "sim_casey",
          displayName: "Casey Morgan",
          roomDisplayName: null,
          nickname: "Casey Morgan",
          alias: null,
          mentionName: "Casey Morgan",
        },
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
      await details.evaluate((el) => {
        el.scrollTop = el.scrollHeight;
      });
      expect(
        await details.evaluate((el) => {
          const header = el.querySelector(".detail-profile");
          return Boolean(header && header.getBoundingClientRect().bottom <= el.getBoundingClientRect().top);
        }),
      ).toBe(true);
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
        payload.items = [...(payload.items ?? []), ...[...syntheticThreads.values()].map(threadRow)];
        await route.fulfill({ response, json: payload });
      });
      await page.route(/\/threads\/([^/?]+)(?:\?.*)?$/, async (route) => {
        const id = decodeURIComponent(new URL(route.request().url()).pathname.split("/").at(-1) ?? "");
        const synthetic = syntheticThreads.get(id);
        if (!synthetic) return route.fallback();
        await route.fulfill({ json: threadRow(synthetic) });
      });
      await page.route(/\/threads\/([^/?]+)\/messages(?:\?.*)?$/, async (route) => {
        const id = decodeURIComponent(new URL(route.request().url()).pathname.split("/").at(-2) ?? "");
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
];
