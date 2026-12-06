// Group Notes (接龙) and Channels contact cards, received through the simulator so the daemon
// parses the same XML shape official clients send.
import { ACCOUNT } from "./accounts.mjs";
import { standardWorld } from "./shared.mjs";

/** The standard chats, then two copies of one Group Note Daniel posts in the group. */
export async function groupNoteWorld(sim) {
  const world = await standardWorld(sim);
  await sim.advance(30);
  await sim.media(world.group, "group_note", { sender: world.daniel });
  await sim.advance(50);
  await sim.media(world.group, "group_note_joined", { sender: world.daniel });
  const messages = await sim.settled(world.group, 6);
  const notes = messages.filter((message) => message.summary?.kind === "group_note");
  if (notes.length !== 2) throw new Error("The Group Note copies have no summary");
  return { ...world, notes: notes.map((note) => note.id) };
}

/** The standard chats, then a Channels contact card from Mei. */
async function channelsCardWorld(sim) {
  const world = await standardWorld(sim);
  await sim.advance(30);
  await sim.media(world.mei, "channels_card");
  const messages = await sim.settled(world.mei, 6);
  if (!messages.some((message) => message.summary?.cardKind === "channels")) throw new Error("The Channels card has no summary");
  return world;
}

export const appMessageScenes = [
  {
    name: "group-note",
    route: "chat",
    description: "A Group Note in a group as two copies, each repeating the whole list, shown as text bubbles with their entry counts.",
    viewports: ["desktop", "narrow"],
    setup: groupNoteWorld,
    target: (world) => ({ account: ACCOUNT.id, thread: world.group }),
    ready: async ({ page, expect }) => {
      await expect(page.locator(".bubble.group-note")).toHaveCount(2);
      await expect(page.getByText("Group Note · 1 entry", { exact: true })).toBeVisible();
      await expect(page.getByText("Group Note · 2 entries", { exact: true })).toBeVisible();
    },
  },
  {
    name: "group-note-join",
    route: "chat",
    description: "The Join Group Note dialog opened under the older copy, listing the newest copy's entries with a field for the next one.",
    viewports: ["desktop", "narrow"],
    setup: groupNoteWorld,
    target: (world) => ({ account: ACCOUNT.id, thread: world.group }),
    ready: async ({ page, expect }) => {
      await expect(page.locator(".bubble.group-note")).toHaveCount(2);
    },
    actions: async ({ page, expect }) => {
      await page.locator(".bubble.group-note").first().getByRole("button", { name: "Join", exact: true }).click();
      const dialog = page.getByRole("dialog", { name: "Join Group Note" });
      await expect(dialog).toBeVisible();
      await expect(dialog.getByText("Daniel dumplings", { exact: true })).toBeVisible();
      await dialog.getByRole("textbox", { name: "Your entry" }).fill("Mei noodles");
      await expect(dialog.getByRole("button", { name: "Add entry" })).toBeEnabled();
    },
  },
  {
    name: "channels-contact-card",
    route: "chat",
    description: "A shared Channels account: its name, verification line and verified mark, with no add-contact action.",
    viewports: ["desktop", "narrow"],
    setup: channelsCardWorld,
    target: (world) => ({ account: ACCOUNT.id, thread: world.mei }),
    ready: async ({ page, expect }) => {
      const card = page.locator(".summary-contact-card").filter({ hasText: "Studio Acoustic" });
      await expect(card).toBeVisible();
      await expect(card.getByText("Channels contact card", { exact: true })).toBeVisible();
      await expect(card.getByText("Music creator", { exact: true })).toBeVisible();
      await expect(card.getByRole("button")).toHaveCount(0);
    },
  },
];
