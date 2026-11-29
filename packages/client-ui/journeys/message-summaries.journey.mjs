// Walkthrough of structured MessageSummary cards, thread previews and quote previews.
import { ACCOUNT } from "../scenes/accounts.mjs";
import { standardWorld } from "../scenes/scenes.mjs";

const summaryMessages = (peerId) => [
  {
    id: "journey-sum-transfer-accepted",
    type: 49,
    appMessageType: 2000,
    direction: "outgoing",
    senderId: "sim_self",
    body: "[Transfer]\n¥0.01 · Accepted",
    summary: {
      kind: "transfer",
      status: "accepted",
      amountText: "¥0.01",
      isGroup: false,
    },
  },
  {
    id: "journey-sum-splitbill",
    type: 49,
    appMessageType: 2001,
    direction: "incoming",
    senderId: peerId,
    body: "[Split Bill]\nTeam dinner",
    summary: {
      kind: "split_bill",
      title: "Team dinner",
      involvement: "payer",
    },
  },
  {
    id: "journey-sum-card-oa",
    type: 42,
    direction: "incoming",
    senderId: peerId,
    body: "[Shared contact]\nWeChat Team",
    summary: {
      kind: "contact_card",
      cardKind: "official_account",
      nickname: "WeChat Team",
      username: "gh_example",
      verified: true,
      certInfo: "Official support updates",
    },
  },
  {
    id: "journey-sum-call-voice",
    type: 50,
    direction: "incoming",
    senderId: peerId,
    body: "[Voice call]\nCall canceled by other user",
    summary: {
      kind: "call",
      media: "voice",
      outcome: "canceled_by_peer",
    },
  },
  {
    id: "journey-sum-note",
    type: 49,
    appMessageType: 24,
    direction: "incoming",
    senderId: peerId,
    body: "[Note]\nWeekend packing list",
    summary: {
      kind: "note",
      title: "Weekend packing list",
      excerpt: "Passport, charger, rain jacket",
    },
  },
  {
    id: "journey-sum-live",
    type: 49,
    appMessageType: 63,
    direction: "incoming",
    senderId: peerId,
    body: "[Channels Live]\nStudio Live\nEvening acoustic session",
    summary: {
      kind: "channels_live",
      hostName: "Studio Live",
      title: "Evening acoustic session",
    },
  },
  {
    id: "journey-sum-transfer-pending",
    type: 49,
    appMessageType: 2000,
    direction: "incoming",
    senderId: peerId,
    body: "[Transfer]\n¥0.01 · Pending\nLunch split",
    summary: {
      kind: "transfer",
      status: "pending",
      amountText: "¥0.01",
      memo: "Lunch split",
      isGroup: false,
    },
  },
  {
    id: "journey-sum-redpacket",
    type: 49,
    appMessageType: 2001,
    direction: "incoming",
    senderId: peerId,
    body: "[Red Packet]\nBest wishes!",
    summary: {
      kind: "red_packet",
      scene: "ordinary",
      status: "unknown",
      greeting: "Best wishes!",
    },
  },
  {
    id: "journey-sum-card-wecom",
    type: 66,
    direction: "incoming",
    senderId: peerId,
    body: "[Shared contact]\nChen Wei",
    summary: {
      kind: "contact_card",
      cardKind: "wecom",
      nickname: "Chen Wei",
      username: "chenwei@openim",
      organization: "Acme Corp",
    },
  },
  {
    id: "journey-sum-call-video",
    type: 50,
    direction: "outgoing",
    senderId: "sim_self",
    body: "[Video call]\nDuration 02:14",
    summary: {
      kind: "call",
      media: "video",
      outcome: "connected",
      durationSeconds: 134,
    },
  },
  {
    id: "journey-sum-miniprogram",
    type: 49,
    appMessageType: 33,
    direction: "incoming",
    senderId: peerId,
    body: "[Mini Program]\nCoffee Express\nGroup order: Iced Oat Latte",
    summary: {
      kind: "mini_program",
      appName: "Coffee Express",
      title: "Group order: Iced Oat Latte",
      description: "Tap on your phone to join",
      isProfileCard: false,
    },
  },
  {
    id: "journey-sum-quote",
    type: 49,
    appMessageType: 57,
    direction: "outgoing",
    senderId: "sim_self",
    body: "Got the transfer, thanks!",
    quote: {
      serverId: "990100",
      type: 49,
      appMessageType: 2000,
      state: "embedded",
      senderId: peerId,
      direction: "incoming",
      embeddedText: "[Transfer]\n¥0.01 · Pending",
      embeddedSummary: {
        kind: "transfer",
        status: "pending",
        amountText: "¥0.01",
        memo: "Lunch split",
        isGroup: false,
      },
      embeddedImage: false,
    },
  },
];

export default {
  description:
    "Browse typed message summary cards (payments, contact cards, call records, Mini Programs, notes, Channels Live) plus sidebar and quote previews.",
  viewport: "desktop",
  setup: standardWorld,
  route: "chat",
  target: (world) => ({ account: ACCOUNT.id, thread: world.mei }),
  prepare: async ({ page, world }) => {
    const cards = summaryMessages(world.mei);
    const patchThread = (thread, idx) =>
      thread.id === world.mei
        ? {
            ...thread,
            lastMessage: {
              ...thread.lastMessage,
              type: 49,
              direction: "incoming",
              text: "[Transfer] ¥0.01 · Pending",
              summary: {
                kind: "transfer",
                status: "pending",
                amountText: "¥0.01",
                memo: "Lunch split",
                isGroup: false,
              },
            },
          }
        : idx === 1 && thread.lastMessage
          ? {
              ...thread,
              lastMessage: {
                ...thread.lastMessage,
                type: 50,
                direction: "incoming",
                text: "Video call",
                summary: {
                  kind: "call",
                  media: "video",
                  outcome: "connected",
                  durationSeconds: 134,
                },
              },
            }
          : thread;
    await page.route(/\/threads(?:\?.*)?$/, async (route) => {
      const response = await route.fetch();
      const body = await response.json();
      const items = (body.items ?? []).map((thread, idx) => patchThread(thread, idx));
      await route.fulfill({ response, json: { ...body, items } });
    });
    await page.route(/\/threads\/[^/]+(?:\?.*)?$/, async (route) => {
      const response = await route.fetch();
      if (!response.ok()) return route.fulfill({ response });
      const body = await response.json();
      await route.fulfill({ response, json: body?.id ? patchThread(body, -1) : body });
    });
    await page.route(/\/threads\/[^/]+\/messages(?:\?.*)?$/, async (route) => {
      const response = await route.fetch();
      const body = await response.json();
      const template = body.items?.[0];
      if (!template) return route.fulfill({ response, json: body });
      const baseMs = Date.parse("2023-11-14T10:00:00.000Z");
      const items = cards
        .map((item, idx) => ({
          ...template,
          ...item,
          createdAt: new Date(baseMs + idx * 60_000).toISOString(),
          serverId: String(990200 + idx),
          quote: item.quote ?? null,
          link: null,
          location: undefined,
          recall: undefined,
          media: [],
        }))
        .reverse();
      await route.fulfill({ response, json: { ...body, items } });
    });
  },
  ready: async ({ page, expect }) => {
    await expect(page.getByText("Got the transfer, thanks!")).toBeVisible();
    await expect(page.locator(".summary-transfer")).toHaveCount(3);
    await expect(page.locator(".summary-redpacket")).toHaveCount(1);
    await expect(page.locator(".summary-contact-card")).toHaveCount(2);
    await expect(page.locator(".summary-call")).toHaveCount(2);
  },
  run: async ({ page, expect, video }) => {
    await video.chapter(
      "Typed message summaries",
      "Sidebar previews, quoted transfers, Mini Program, video call, and WeCom card",
    );
    await video.caption(
      "Sidebar rows and quoted replies render localized text directly from summary",
    );
    await expect(page.getByText("Got the transfer, thanks!")).toBeVisible();
    await video.pause(1800);

    await video.chapter(
      "Payments, notes and Channels Live",
      "Pending transfer, red packet, Channels Live, and saved notes",
    );
    await video.caption(
      "Transfer cards display amount, status, and memo; red packets stay read-only",
    );
    const redPacket = page.locator(".summary-redpacket").first();
    await redPacket.scrollIntoViewIfNeeded();
    await expect(redPacket).toBeVisible();
    await video.pause(2000);

    await video.chapter(
      "Official accounts, calls and split bills",
      "Verified Official Account card, missed voice call, split bill, and accepted transfer",
    );
    await video.caption(
      "Verified badges, call outcomes, and settled transfer styling derive from typed fields",
    );
    const firstTransfer = page.locator(".summary-transfer").first();
    await firstTransfer.scrollIntoViewIfNeeded();
    await expect(firstTransfer).toBeVisible();
    await video.pause(2200);
    await video.caption(null);
  },
};
