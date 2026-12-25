// Temporary PR journey: translate a message, switch target language inline, clear it, and transcribe & translate a voice note.
import { WECHAT_MESSAGE_TYPE } from "@agent-wechat/shared";
import { ACCOUNT } from "../scenes/accounts.mjs";
import { standardWorld } from "../scenes/scenes.mjs";

export default {
  description: "Translate a Chinese message inline, switch its target language, clear the translation, and transcribe & translate a voice note.",
  viewport: "desktop",
  setup: async (sim) => {
    const world = await standardWorld(sim);
    await sim.advance(30);
    await sim.inbound(world.group, "新版联系人卡片和语音转文字的标注已经更新好了，麻烦大家下午两点前过一遍。", { sender: world.mei });
    await sim.advance(30);
    await sim.media(world.group, "voice", { sender: world.mei });
    const messages = await sim.settled(world.group, 6);
    const zhMsg = messages.find((m) => m.body?.includes("新版联系人卡片"));
    const voice = messages.find((m) => m.type === WECHAT_MESSAGE_TYPE.VOICE);
    return { ...world, zhId: zhMsg.id, voiceId: voice.id };
  },
  route: "chat",
  target: (world) => ({ account: ACCOUNT.id, thread: world.group }),
  ready: async ({ page, expect, world }) => {
    await expect(page.locator(`article[data-message-id="${world.zhId}"]`)).toBeVisible();
    await expect(page.locator(`article[data-message-id="${world.voiceId}"]`)).toBeVisible();
  },
  run: async ({ page, expect, world, video }) => {
    const zhArticle = page.locator(`article[data-message-id="${world.zhId}"]`);
    const voiceArticle = page.locator(`article[data-message-id="${world.voiceId}"]`);

    await video.chapter("Translate message", "Hover a message and click Translate");
    await zhArticle.hover();
    await zhArticle.getByRole("button", { name: "Translate" }).click();
    await expect(zhArticle.getByText("The updated contact card and voice-to-text notes are ready")).toBeVisible();
    await video.pause(1200);

    await video.caption("Switch languages directly at the bottom of the bubble");
    await zhArticle.getByRole("button", { name: /Translation language:/ }).click();
    await page.getByRole("menuitemradio", { name: "日本語" }).click();
    await expect(zhArticle.getByText("新しい連絡先カードと音声文字起こしの仕様を更新しました")).toBeVisible();
    await video.pause(1200);

    await video.caption("Clear removes the saved translation from the message");
    await zhArticle.getByRole("button", { name: "Clear" }).click();
    await expect(zhArticle.getByText("新しい連絡先カード")).toHaveCount(0);
    await video.pause(800);

    await video.chapter("Voice note translation", "Untranscribed voice notes offer one-click Transcribe & translate");
    await voiceArticle.hover();
    await voiceArticle.getByRole("button", { name: "Translate" }).click();
    await expect(voiceArticle.getByRole("button", { name: "Transcribe & translate" })).toBeVisible();
    await video.pause(800);
    await voiceArticle.getByRole("button", { name: "Transcribe & translate" }).click();
    await expect(voiceArticle.getByText("明日の夜一緒に食事しましょう")).toBeVisible();
    await video.pause(1600);
  },
};
