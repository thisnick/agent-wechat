// Temporary PR journey: transcribe a voice note inline with the Text button, hide it, and show it again.
import { WECHAT_MESSAGE_TYPE } from "@agent-wechat/shared";
import { ACCOUNT } from "../scenes/accounts.mjs";
import { standardWorld } from "../scenes/scenes.mjs";

export default {
  description: "Convert an incoming voice note to text inline, copy it, hide it, and reopen the saved transcript.",
  viewport: "desktop",
  setup: async (sim) => {
    const world = await standardWorld(sim);
    await sim.advance(30);
    await sim.media(world.mei, "voice");
    const messages = await sim.settled(world.mei, 6);
    const voice = messages.find((m) => m.type === WECHAT_MESSAGE_TYPE.VOICE);
    return { ...world, voiceId: voice.id };
  },
  route: "chat",
  target: (world) => ({ account: ACCOUNT.id, thread: world.mei }),
  ready: async ({ page, expect, world }) => {
    await expect(page.locator(`article[data-message-id="${world.voiceId}"]`).getByRole("button", { name: "Convert voice note to text" })).toBeVisible();
  },
  run: async ({ page, expect, world, video }) => {
    const voice = page.locator(`article[data-message-id="${world.voiceId}"]`);

    await video.chapter("Voice to text", "Click Text on the voice note to transcribe it inline");
    await video.caption("Only one speech-to-text control sits on the voice note itself");
    await voice.getByRole("button", { name: "Convert voice note to text" }).click();
    await expect(voice.getByText("明天晚上一起吃饭吧")).toBeVisible();
    await video.pause(1400);

    await video.caption("Hide collapses the text locally; Show text restores the saved transcript immediately");
    await voice.getByRole("button", { name: "Hide" }).click();
    await expect(voice.getByRole("button", { name: "Show text" })).toBeVisible();
    await video.pause(900);
    await voice.getByRole("button", { name: "Show text" }).click();
    await expect(voice.getByText("明天晚上一起吃饭吧")).toBeVisible();
    await video.pause(1500);
  },
};
