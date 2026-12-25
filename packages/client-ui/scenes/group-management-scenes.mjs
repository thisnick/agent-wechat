import { ACCOUNT } from "./accounts.mjs";
import { standardWorld, viewports } from "./shared.mjs";

async function seedManagedGroupWorld(sim) {
  const world = await standardWorld(sim);
  await sim.advance(30);
  await sim.inbound(world.group, "Meet at the north parking lot at 8:00 AM sharp.", { sender: "sim_mei" });
  await sim.advance(30);
  await sim.inbound(world.group, "Bring layers, water bottles, and trail snacks for the ridge.", { sender: "sim_daniel" });
  await sim.settled(world.group, 6);
  const messages = await sim.messages(world.group);
  const meetMsg = messages.find((m) => m.body === "Meet at the north parking lot at 8:00 AM sharp.");
  const driveMsg = messages.find((m) => m.body === "I can take my car, it fits four");
  const lastMsg = messages.find((m) => m.body === "Bring layers, water bottles, and trail snacks for the ridge.");
  if (!meetMsg || !driveMsg || !lastMsg) throw new Error("Expected seeded group messages");

  await sim.client.pinGroupMessage(ACCOUNT.id, world.group, driveMsg.id);
  await sim.client.pinGroupMessage(ACCOUNT.id, world.group, meetMsg.id);
  await sim.client.setGroupJoinApproval(ACCOUNT.id, world.group, true);
  await sim.client.addGroupAdministrator(ACCOUNT.id, world.group, "sim_mei");
  return { ...world, meetMsg: meetMsg.id, driveMsg: driveMsg.id, lastMsg: lastMsg.id };
}

async function seedFivePinsWorld(sim) {
  const world = await standardWorld(sim);
  const bodies = [
    "Pin 1: Trailhead address and parking pass details",
    "Pin 2: Carpool pickup schedule from downtown",
    "Pin 3: Weather forecast and wind advisory",
    "Pin 4: Lunch stop menu at Cedar Bistro",
    "Pin 5: Emergency contact numbers for the weekend",
    "Pin 6: Extra headlamp and first-aid kit checklist",
  ];
  for (const [index, body] of bodies.entries()) {
    await sim.advance(20);
    await sim.inbound(world.group, body, { sender: index % 2 === 0 ? "sim_mei" : "sim_daniel" });
  }
  await sim.settled(world.group, 4 + bodies.length);
  const messages = await sim.messages(world.group);
  const seeded = bodies.map((body) => {
    const found = messages.find((m) => m.body === body);
    if (!found) throw new Error(`Missing seeded message: ${body}`);
    return found.id;
  });
  for (const id of seeded.slice(0, 5)) {
    await sim.client.pinGroupMessage(ACCOUNT.id, world.group, id);
  }
  return { ...world, sixthMsg: seeded[5] };
}

async function assertMenuVisibleAboveComposer(page, expect) {
  const menu = page.locator(".message-menu-items[role='menu']");
  await expect(menu).toBeVisible();
  const geometry = await page.evaluate(() => {
    const panel = document.querySelector(".message-menu-items[role='menu']");
    const composer = document.querySelector(".composer-wrap");
    if (!panel) return null;
    const rect = panel.getBoundingClientRect();
    const buttons = [...panel.querySelectorAll("button")];
    const hitChecks = buttons.map((btn) => {
      const r = btn.getBoundingClientRect();
      const cx = r.left + r.width / 2;
      const cy = r.top + r.height / 2;
      const topEl = document.elementFromPoint(cx, cy);
      return {
        text: btn.textContent?.trim() ?? "",
        inViewport: r.top >= -1 && r.bottom <= window.innerHeight + 1 && r.left >= -1 && r.right <= window.innerWidth + 1,
        clickable: Boolean(topEl && (topEl === btn || btn.contains(topEl))),
      };
    });
    const composerRect = composer ? composer.getBoundingClientRect() : null;
    return {
      vw: window.innerWidth,
      vh: window.innerHeight,
      rect: { top: rect.top, bottom: rect.bottom, left: rect.left, right: rect.right },
      composerTop: composerRect ? composerRect.top : null,
      hitChecks,
    };
  });
  expect(geometry).not.toBeNull();
  expect(geometry.rect.top).toBeGreaterThanOrEqual(-1);
  expect(geometry.rect.bottom).toBeLessThanOrEqual(geometry.vh + 1);
  expect(geometry.rect.left).toBeGreaterThanOrEqual(-1);
  expect(geometry.rect.right).toBeLessThanOrEqual(geometry.vw + 1);
  expect(geometry.hitChecks.length).toBeGreaterThan(0);
  for (const check of geometry.hitChecks) {
    expect(check.inViewport, `menu button "${check.text}" inside viewport`).toBe(true);
    expect(check.clickable, `menu button "${check.text}" unobstructed above composer`).toBe(true);
  }
  return geometry;
}

async function scrollDetailsToGroupManagement(page) {
  const section = page.getByRole("complementary", { name: "Conversation details" }).locator(".group-pins-section");
  await section.evaluate((el) => el.scrollIntoView({ block: "start", behavior: "instant" }));
}

export const groupManagementScenes = [
  {
    name: "group-pins-owner",
    route: "info",
    description:
      "Group chat with dismissible pinned strip, side-panel pinned messages, join approval, owner/admin pills, and last-message menu flipping upward above the composer.",
    viewports: ["desktop", "narrow"],
    setup: seedManagedGroupWorld,
    target: (world) => ({ account: ACCOUNT.id, thread: world.group }),
    ready: async ({ page, expect }) => {
      const panel = page.getByRole("complementary", { name: "Conversation details" });
      await expect(panel).toBeVisible();
      await expect(panel.getByText("2 / 5")).toBeVisible();
      await expect(panel.getByRole("switch", { name: "Join approval" })).toHaveAttribute("aria-checked", "true");
      await expect(panel.getByRole("button", { name: /Administrators/ })).toBeVisible();
    },
    actions: async ({ page, expect, world }) => {
      const panel = page.getByRole("complementary", { name: "Conversation details" });
      await expect(panel.locator(".member-role-badge.is-owner")).toHaveText("Owner");
      await expect(panel.locator(".member-role-badge.is-admin")).toHaveText("Admin");
      // Chat messages themselves must not show pinned outlines or tags.
      await expect(page.locator(".message-pinned-tag")).toHaveCount(0);
      await scrollDetailsToGroupManagement(page);

      if (page.viewportSize().width === viewports.desktop.width) {
        const banner = page.getByRole("region", { name: "Pinned messages" });
        await expect(banner).toBeVisible();
        await expect(banner.getByRole("button", { name: "2 pinned" })).toBeVisible();

        const lastMsg = page.locator(`article[data-message-id="${world.lastMsg}"]`);
        await lastMsg.scrollIntoViewIfNeeded();

        // First verify the last-message context menu stays unobstructed in a short window.
        await page.setViewportSize({ width: viewports.desktop.width, height: 420 });
        await lastMsg.hover();
        await lastMsg.locator('summary[aria-label="More message actions"]').click();
        await assertMenuVisibleAboveComposer(page, expect);
        await page.keyboard.press("Escape");

        // Restore desktop viewport and leave the last-message menu open upward above the composer.
        await page.setViewportSize(viewports.desktop);
        await scrollDetailsToGroupManagement(page);
        await lastMsg.scrollIntoViewIfNeeded();
        await lastMsg.hover();
        await lastMsg.locator('summary[aria-label="More message actions"]').click();
        const geometry = await assertMenuVisibleAboveComposer(page, expect);
        expect(geometry.rect.bottom).toBeLessThanOrEqual((geometry.composerTop ?? geometry.vh) + 1);
        await expect(page.getByRole("menu").getByRole("menuitem", { name: "Pin in group" })).toBeVisible();
      }
    },
  },
  {
    name: "group-pins-phone",
    route: "chat",
    description: "Phone-width group chat showing the dismissible pinned strip and the last message overflow menu fully visible above the composer.",
    viewports: ["narrow", "compact"],
    setup: seedManagedGroupWorld,
    target: (world) => ({ account: ACCOUNT.id, thread: world.group }),
    ready: async ({ page, expect, world }) => {
      await expect(page.getByRole("region", { name: "Pinned messages" })).toBeVisible();
      await expect(page.locator(`article[data-message-id="${world.lastMsg}"]`)).toBeVisible();
    },
    actions: async ({ page, expect, world }) => {
      const lastMsg = page.locator(`article[data-message-id="${world.lastMsg}"]`);
      await lastMsg.scrollIntoViewIfNeeded();
      await lastMsg.hover();
      await lastMsg.locator('summary[aria-label="More message actions"]').click();
      await assertMenuVisibleAboveComposer(page, expect);
      await expect(page.getByRole("menu").getByRole("menuitem", { name: "Pin in group" })).toBeVisible();
    },
  },
  {
    name: "group-pins-limit-dialog",
    route: "chat",
    description: "Confirmation dialog prompting to replace the oldest pin when pinning a sixth message in a full group.",
    viewports: ["desktop"],
    setup: seedFivePinsWorld,
    target: (world) => ({ account: ACCOUNT.id, thread: world.group }),
    ready: async ({ page, expect, world }) => {
      await expect(page.getByRole("region", { name: "Pinned messages" }).getByRole("button", { name: "5 pinned" })).toBeVisible();
      await expect(page.locator(`article[data-message-id="${world.sixthMsg}"]`)).toBeVisible();
    },
    actions: async ({ page, expect, world }) => {
      const sixth = page.locator(`article[data-message-id="${world.sixthMsg}"]`);
      await sixth.scrollIntoViewIfNeeded();
      await sixth.hover();
      await sixth.locator('summary[aria-label="More message actions"]').click();
      await page.getByRole("menu").getByRole("menuitem", { name: "Pin in group" }).click();
      const confirmDialog = page.getByRole("dialog", { name: "Pin message" });
      await expect(confirmDialog).toBeVisible();
      await confirmDialog.getByRole("button", { name: "Pin", exact: true }).click();
      const replaceDialog = page.getByRole("dialog", { name: "Group already has 5 pins" });
      await expect(replaceDialog).toBeVisible();
      await expect(replaceDialog.getByText(/Pin 1: Trailhead address/)).toBeVisible();
      await expect(replaceDialog.getByRole("button", { name: "Replace earliest pin" })).toBeEnabled();
    },
  },
  {
    name: "group-pins-dark",
    route: "info",
    description: "Dark-theme group conversation with pinned strip, side-panel pinned messages, join approval switch, and owner/admin badges.",
    viewports: ["desktop"],
    setup: seedManagedGroupWorld,
    target: (world) => ({ account: ACCOUNT.id, thread: world.group }),
    prepare: async ({ page }) => {
      await page.addInitScript(() => {
        try {
          localStorage.setItem("agentwechat-theme", "dark");
        } catch {}
      });
    },
    ready: async ({ page, expect }) => {
      const panel = page.getByRole("complementary", { name: "Conversation details" });
      await expect(panel).toBeVisible();
      await expect(page.getByRole("region", { name: "Pinned messages" })).toBeVisible();
      await expect(panel.getByText("2 / 5")).toBeVisible();
      await expect(panel.getByRole("switch", { name: "Join approval" })).toHaveAttribute("aria-checked", "true");
    },
    actions: async ({ page }) => {
      await scrollDetailsToGroupManagement(page);
    },
  },
  {
    name: "group-admins-dialog",
    route: "info",
    description: "Owner-only Administrators dialog listing non-owner group members with administrator toggle switches and limit count.",
    viewports: ["desktop", "narrow"],
    setup: seedManagedGroupWorld,
    target: (world) => ({ account: ACCOUNT.id, thread: world.group }),
    ready: async ({ page, expect }) => {
      const panel = page.getByRole("complementary", { name: "Conversation details" });
      await expect(panel).toBeVisible();
      await expect(panel.getByRole("button", { name: /Administrators/ })).toBeEnabled();
    },
    actions: async ({ page, expect }) => {
      const panel = page.getByRole("complementary", { name: "Conversation details" });
      await panel.getByRole("button", { name: /Administrators/ }).click();
      const dialog = page.getByRole("dialog", { name: /Administrators/ });
      await expect(dialog).toBeVisible();
      await expect(dialog.getByText("1 / 3")).toBeVisible();
      await expect(dialog.getByRole("switch", { name: "Remove Mei Chen as administrator" })).toHaveAttribute("aria-checked", "true");
      await expect(dialog.getByRole("switch", { name: "Make Daniel Park an administrator" })).toHaveAttribute("aria-checked", "false");
    },
  },
  {
    name: "group-member-readonly",
    route: "info",
    description: "Group details viewed by an ordinary member showing pinned messages without unpin buttons, read-only join approval, and owner/admin badges.",
    viewports: ["desktop"],
    setup: seedManagedGroupWorld,
    target: (world) => ({ account: ACCOUNT.id, thread: world.group }),
    prepare: async ({ page }) => {
      await page.route(/\/v1\/accounts\/[^/]+\/groups\/[^/]+$/, async (route) => {
        if (route.request().method() !== "GET") return route.continue();
        const response = await route.fetch();
        if (!response.ok()) return route.fulfill({ response });
        const data = await response.json();
        await route.fulfill({
          json: {
            ...data,
            ownerId: "sim_mei",
            administratorIds: ["sim_daniel"],
            canMentionAll: false,
            joinApproval: true,
          },
        });
      });
      await page.route(/\/v1\/accounts\/[^/]+\/groups\/[^/]+\/pins$/, async (route) => {
        if (route.request().method() !== "GET") return route.continue();
        const response = await route.fetch();
        if (!response.ok()) return route.fulfill({ response });
        const data = await response.json();
        await route.fulfill({
          json: {
            items: [
              ...data.items,
              {
                id: 1,
                messageId: null,
                serverId: "888888888",
                messageType: 1,
                summary: "House rules and weekend packing list",
                senderId: "sim_mei",
                pinnedById: "sim_mei",
              },
            ],
          },
        });
      });
    },
    ready: async ({ page, expect }) => {
      const panel = page.getByRole("complementary", { name: "Conversation details" });
      await expect(panel).toBeVisible();
      await expect(panel.getByText("3 / 5")).toBeVisible();
      await expect(panel.getByText("House rules and weekend packing list")).toBeVisible();
    },
    actions: async ({ page, expect, world }) => {
      const panel = page.getByRole("complementary", { name: "Conversation details" });
      await expect(panel.getByText("Not in local history")).toHaveCount(0);
      await expect(panel.getByRole("button", { name: "Unpin message" })).toHaveCount(0);
      await expect(panel.getByRole("button", { name: /Administrators/ })).toHaveCount(0);
      await expect(panel.getByRole("switch", { name: "Join approval" })).toHaveCount(0);
      await expect(panel.locator(".group-approval-readonly")).toHaveText("On");
      await expect(panel.locator(".member-role-badge.is-owner")).toHaveText("Owner");
      await expect(panel.locator(".member-role-badge.is-admin")).toHaveText("Admin");

      // Verify ordinary members do not see "Pin in group" in the message menu.
      const lastMsg = page.locator(`article[data-message-id="${world.lastMsg}"]`);
      await lastMsg.scrollIntoViewIfNeeded();
      await lastMsg.hover();
      await lastMsg.locator('summary[aria-label="More message actions"]').click();
      await expect(page.getByRole("menu").getByRole("menuitem", { name: "Pin in group" })).toHaveCount(0);
      await page.keyboard.press("Escape");
      await scrollDetailsToGroupManagement(page);
    },
  },
  {
    name: "group-management-flow",
    route: "info",
    coveredBy: "chat-info",
    description: "Interactive verification of pinning, unpinning, join approval, administrators, refusal/uncertain errors, and unknown join approval.",
    viewports: ["desktop"],
    setup: standardWorld,
    target: (world) => ({ account: ACCOUNT.id, thread: world.group }),
    ready: async ({ page, expect }) => {
      const panel = page.getByRole("complementary", { name: "Conversation details" });
      await expect(panel).toBeVisible();
      await expect(panel.getByText("No pinned messages yet.")).toBeVisible();
      await expect(panel.getByRole("switch", { name: "Join approval" })).toHaveAttribute("aria-checked", "false");
    },
    actions: async ({ page, expect }) => {
      const panel = page.getByRole("complementary", { name: "Conversation details" });

      // 1. Pin a message with confirmation, verify banner & side panel, then unpin with confirmation.
      const msg = page.locator("article.message", { hasText: "Who is driving on Saturday?" });
      await msg.hover();
      await msg.locator('summary[aria-label="More message actions"]').click();
      await page.getByRole("menu").getByRole("menuitem", { name: "Pin in group" }).click();
      const pinDialog = page.getByRole("dialog", { name: "Pin message" });
      await expect(pinDialog).toBeVisible();
      await pinDialog.getByRole("button", { name: "Pin", exact: true }).click();
      await expect(pinDialog).toBeHidden();
      await expect(page.getByRole("region", { name: "Pinned messages" })).toBeVisible();
      await expect(panel.getByText("1 / 5")).toBeVisible();

      await panel.getByRole("button", { name: "Unpin message" }).click();
      const unpinDialog = page.getByRole("dialog", { name: "Unpin message" });
      await expect(unpinDialog).toBeVisible();
      await unpinDialog.getByRole("button", { name: "Unpin", exact: true }).click();
      await expect(unpinDialog).toBeHidden();
      await expect(page.getByRole("region", { name: "Pinned messages" })).toHaveCount(0);
      await expect(panel.getByText("No pinned messages yet.")).toBeVisible();

      // 2. Toggle Join approval on, then handle a simulated refusal and uncertain outcome cleanly.
      const approvalSwitch = panel.getByRole("switch", { name: "Join approval" });
      await approvalSwitch.click();
      await expect(approvalSwitch).toHaveAttribute("aria-checked", "true");

      let approvalFault = "group_change_rejected";
      await page.route(/\/v1\/accounts\/[^/]+\/groups\/[^/]+\/join-approval$/, async (route) => {
        if (!approvalFault) return route.continue();
        const code = approvalFault;
        approvalFault = null;
        await route.fulfill({ status: 502, json: { error: { code } } });
      });
      await approvalSwitch.click();
      await expect(panel.getByRole("alert")).toContainText("Only the group owner can change join approval");
      await expect(approvalSwitch).toHaveAttribute("aria-checked", "true");

      approvalFault = "group_change_uncertain";
      await approvalSwitch.click();
      await expect(panel.getByRole("alert")).toContainText("Couldn’t confirm the change");
      await panel.getByRole("button", { name: "Try again" }).click();
      await expect(approvalSwitch).toHaveAttribute("aria-checked", "false");

      // 3. Add and remove an administrator in the Administrators dialog.
      await panel.getByRole("button", { name: /Administrators/ }).click();
      const adminsDialog = page.getByRole("dialog", { name: /Administrators/ });
      await expect(adminsDialog).toBeVisible();
      const makeMei = adminsDialog.getByRole("switch", { name: "Make Mei Chen an administrator" });
      await makeMei.click();
      await expect(adminsDialog.getByRole("switch", { name: "Remove Mei Chen as administrator" })).toHaveAttribute("aria-checked", "true");
      await adminsDialog.getByRole("button", { name: "Done" }).click();
      await expect(adminsDialog).toBeHidden();
      await expect(panel.locator(".member-role-badge.is-admin")).toHaveText("Admin");
    },
  },
];
