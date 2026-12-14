// Ordinary WeChat Red Packets: cover dialog with Open button, opened receipt details,
// and group lucky-draw claim records backed by the stateful simulator.
import { ACCOUNT } from "./accounts.mjs";
import { standardWorld } from "./shared.mjs";

async function redPacketWorld(sim) {
  const world = await standardWorld(sim);
  await sim.advance(30);
  await sim.media(world.mei, "red_packet");
  await sim.settled(world.mei, 6);
  return world;
}

async function groupRedPacketWorld(sim) {
  const world = await standardWorld(sim);
  await sim.advance(30);
  await sim.media(world.group, "red_packet_group", { sender: world.mei });
  await sim.settled(world.group, 5);
  return world;
}

const directTarget = (world) => ({ account: ACCOUNT.id, thread: world.mei });
const groupTarget = (world) => ({ account: ACCOUNT.id, thread: world.group });

export const redPacketScenes = [
  {
    name: "red-packet-cover",
    route: "chat",
    description: "Cover dialog opened from an ordinary Red Packet bubble, showing sender, greeting and Open seal.",
    viewports: ["desktop", "narrow"],
    setup: redPacketWorld,
    target: directTarget,
    ready: async ({ page, expect }) => {
      await expect(page.getByRole("button", { name: "Open Red Packet: Best wishes!" })).toBeVisible();
    },
    actions: async ({ page, expect }) => {
      await page.getByRole("button", { name: "Open Red Packet: Best wishes!" }).click();
      const dialog = page.getByRole("dialog", { name: "Red Packet: Best wishes!" });
      await expect(dialog).toBeVisible();
      await expect(dialog.getByText("Mei Chen’s Red Packet")).toBeVisible();
      await expect(dialog.getByRole("button", { name: "Open Red Packet" })).toBeVisible();
    },
  },
  {
    name: "red-packet-opened",
    route: "chat",
    description: "Receipt detail dialog after opening a Red Packet, showing the claimed amount, deposit note and claim record.",
    viewports: ["desktop", "narrow"],
    setup: redPacketWorld,
    target: directTarget,
    ready: async ({ page, expect }) => {
      await expect(page.getByRole("button", { name: "Open Red Packet: Best wishes!" })).toBeVisible();
    },
    actions: async ({ page, expect }) => {
      await page.getByRole("button", { name: "Open Red Packet: Best wishes!" }).click();
      const dialog = page.getByRole("dialog", { name: "Red Packet: Best wishes!" });
      await dialog.getByRole("button", { name: "Open Red Packet" }).click();
      await expect(dialog.getByText("¥8.88").first()).toBeVisible();
      await expect(dialog.getByText("Deposited to Balance")).toBeVisible();
      await expect(dialog.getByText("1/1 opened, ¥8.88 total")).toBeVisible();
      await expect(page.locator(".summary-redpacket.is-settled")).toHaveCount(1);
    },
  },
  {
    name: "red-packet-group-opened",
    route: "chat",
    description: "Group lucky-draw Red Packet opened to show multiple claim records and the Luckiest draw badge.",
    viewports: ["desktop"],
    setup: groupRedPacketWorld,
    target: groupTarget,
    ready: async ({ page, expect }) => {
      await expect(page.getByRole("button", { name: "Open Red Packet: Team coffee!" })).toBeVisible();
    },
    actions: async ({ page, expect }) => {
      await page.getByRole("button", { name: "Open Red Packet: Team coffee!" }).click();
      const dialog = page.getByRole("dialog", { name: "Red Packet: Team coffee!" });
      await dialog.getByRole("button", { name: "Open Red Packet" }).click();
      await expect(dialog.getByText("¥6.66").first()).toBeVisible();
      await expect(dialog.getByText("Luckiest draw")).toBeVisible();
      await expect(dialog.getByText("Daniel Park")).toBeVisible();
      await expect(page.locator(".summary-redpacket.is-settled")).toHaveCount(1);
    },
  },
  {
    name: "red-packet-settled",
    route: "chat",
    description: "Group chat showing a settled Red Packet bubble after opening and closing the dialog.",
    viewports: ["desktop"],
    setup: groupRedPacketWorld,
    target: groupTarget,
    ready: async ({ page, expect }) => {
      await expect(page.getByRole("button", { name: "Open Red Packet: Team coffee!" })).toBeVisible();
    },
    actions: async ({ page, expect }) => {
      await page.getByRole("button", { name: "Open Red Packet: Team coffee!" }).click();
      const dialog = page.getByRole("dialog", { name: "Red Packet: Team coffee!" });
      await dialog.getByRole("button", { name: "Open Red Packet" }).click();
      await expect(dialog.getByText("¥6.66").first()).toBeVisible();
      await dialog.getByRole("button", { name: "Close" }).click();
      await expect(page.locator(".summary-redpacket.is-settled")).toHaveCount(1);
    },
  },
];
