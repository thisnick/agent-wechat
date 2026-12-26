// Voice-to-text transcription (#1440) and inline message translation (#1441) visual review scenes.
import { WECHAT_MESSAGE_TYPE } from "@agent-wechat/shared";
import { ACCOUNT } from "./accounts.mjs";
import { standardWorld } from "./shared.mjs";

async function voiceTranscriptWorld(sim) {
  const world = await standardWorld(sim);
  await sim.advance(30);
  await sim.media(world.mei, "voice");
  await sim.advance(30);
  await sim.media(world.mei, "voice", { self: true });
  await sim.advance(30);
  await sim.media(world.mei, "voice");
  const messages = await sim.settled(world.mei, 8);
  const voices = messages.filter((m) => m.type === WECHAT_MESSAGE_TYPE.VOICE);
  if (voices.length < 3) throw new Error("Expected three voice messages in voiceTranscriptWorld");
  const oldestFirst = [...voices].reverse();
  await sim.client.transcribeMessage(ACCOUNT.id, oldestFirst[0].id);
  await sim.client.transcribeMessage(ACCOUNT.id, oldestFirst[1].id);
  return {
    ...world,
    transcribedIn: oldestFirst[0].id,
    transcribedOut: oldestFirst[1].id,
    untranscribed: oldestFirst[2].id,
  };
}

async function voiceTranscriptStatesWorld(sim) {
  const world = await standardWorld(sim);
  await sim.advance(30);
  await sim.media(world.mei, "voice");
  await sim.advance(30);
  await sim.media(world.mei, "voice");
  const messages = await sim.settled(world.mei, 7);
  const voices = messages.filter((m) => m.type === WECHAT_MESSAGE_TYPE.VOICE);
  if (voices.length < 2) throw new Error("Expected two voice messages in voiceTranscriptStatesWorld");
  const oldestFirst = [...voices].reverse();
  return {
    ...world,
    noSpeechVoice: oldestFirst[0].id,
    errorVoice: oldestFirst[1].id,
  };
}

async function messageTranslationWorld(sim) {
  const world = await standardWorld(sim);
  await sim.advance(30);
  await sim.inbound(world.group, "新版联系人卡片和语音转文字的标注已经更新好了，麻烦大家下午两点前过一遍。", { sender: world.mei });
  const afterZh = await sim.settled(world.group, 5);
  const zhMsg = afterZh.find((m) => m.body?.includes("新版联系人卡片"));
  if (!zhMsg?.serverId) throw new Error("Expected Chinese group message");
  await sim.advance(30);
  await sim.inbound(world.group, "確認しました！ダークモードのコントラストも一緒にチェックします。", {
    sender: world.daniel,
    replyTo: zhMsg.serverId,
  });
  await sim.advance(30);
  await sim.inbound(world.group, "顺便说一下，翻译语言可以直接在气泡底部切换，不用打开设置页。", { sender: world.mei });
  await sim.advance(30);
  await sim.media(world.group, "voice", { sender: world.mei });
  const all = await sim.settled(world.group, 8);
  const jaReply = all.find((m) => m.body?.includes("ダークモード"));
  const untranslated = all.find((m) => m.body?.includes("气泡底部切换"));
  const voice = all.find((m) => m.type === WECHAT_MESSAGE_TYPE.VOICE);
  if (!jaReply || !untranslated || !voice) throw new Error("Expected translation seed messages");
  await sim.client.translateMessage(ACCOUNT.id, zhMsg.id, "en");
  await sim.client.translateMessage(ACCOUNT.id, jaReply.id, "en");
  return {
    ...world,
    zhMsg: zhMsg.id,
    jaReply: jaReply.id,
    untranslated: untranslated.id,
    voiceMsg: voice.id,
  };
}

// Keep the translated message and voice note both in view at the bottom of the group
// chat, with the right-aligned language menu clear of the incoming voice prompt.
async function messageTranslationMenuWorld(sim) {
  const world = await standardWorld(sim);
  await sim.advance(30);
  await sim.inbound(world.group, "I booked the place near the station", { self: true });
  await sim.advance(30);
  await sim.media(world.group, "voice", { sender: world.mei });
  const all = await sim.settled(world.group, 6);
  const translated = all.find((m) => m.body === "I booked the place near the station");
  const voice = all.find((m) => m.type === WECHAT_MESSAGE_TYPE.VOICE);
  if (!translated || !voice) throw new Error("Expected translation menu seed messages");
  await sim.client.translateMessage(ACCOUNT.id, translated.id, "zh_CN");
  return {
    ...world,
    translatedMsg: translated.id,
    voiceMsg: voice.id,
  };
}

export const messageReadingScenes = [
  {
    name: "voice-transcript",
    route: "chat",
    description:
      "Voice notes in a direct chat showing saved incoming and outgoing transcripts with Copy/Hide alongside an untranscribed note with its Text button.",
    viewports: ["desktop", "narrow"],
    setup: voiceTranscriptWorld,
    target: (world) => ({ account: ACCOUNT.id, thread: world.mei }),
    ready: async ({ page, expect, world }) => {
      await expect(page.locator(`article[data-message-id="${world.transcribedIn}"]`).getByText("明天晚上一起吃饭吧")).toBeVisible();
      await expect(page.locator(`article[data-message-id="${world.transcribedOut}"]`).getByText("Sounds great")).toBeVisible();
      await expect(page.locator(`article[data-message-id="${world.untranscribed}"]`).getByRole("button", { name: "Convert voice note to text" })).toBeVisible();
    },
  },
  {
    name: "voice-transcript-states",
    route: "chat",
    description: "Voice note transcription edge states showing a calm no-speech result with Try again and a connection/service error with Retry.",
    viewports: ["desktop"],
    setup: voiceTranscriptStatesWorld,
    target: (world) => ({ account: ACCOUNT.id, thread: world.mei }),
    prepare: async ({ page, world }) => {
      await page.route(`**/messages/${encodeURIComponent(world.noSpeechVoice)}/transcript`, (route) =>
        route.fulfill({ status: 200, contentType: "application/json", body: JSON.stringify({ provider: "wechat", status: "failed", text: "" }) }),
      );
      await page.route(`**/messages/${encodeURIComponent(world.errorVoice)}/transcript`, (route) =>
        route.fulfill({
          status: 502,
          contentType: "application/json",
          body: JSON.stringify({ error: { code: "voice_transcription_failed", message: "Transcription failed" } }),
        }),
      );
    },
    ready: async ({ page, expect, world }) => {
      await expect(page.locator(`article[data-message-id="${world.noSpeechVoice}"]`).getByRole("button", { name: "Convert voice note to text" })).toBeVisible();
      await expect(page.locator(`article[data-message-id="${world.errorVoice}"]`).getByRole("button", { name: "Convert voice note to text" })).toBeVisible();
    },
    actions: async ({ page, expect, world }) => {
      await page.locator(`article[data-message-id="${world.noSpeechVoice}"]`).getByRole("button", { name: "Convert voice note to text" }).click();
      await expect(page.getByText("No speech recognized in this voice note.")).toBeVisible();
      await page.locator(`article[data-message-id="${world.errorVoice}"]`).getByRole("button", { name: "Convert voice note to text" }).click();
      await expect(page.getByText("Couldn’t transcribe this voice note.")).toBeVisible();
    },
  },
  {
    name: "message-translation",
    route: "chat",
    description:
      "Group chat with inline English translations on a Chinese message and a Japanese quoted reply, plus an untranslated message showing the Translate toolbar action.",
    viewports: ["desktop", "narrow"],
    setup: messageTranslationWorld,
    target: (world) => ({ account: ACCOUNT.id, thread: world.group }),
    ready: async ({ page, expect, world }) => {
      await expect(
        page.locator(`article[data-message-id="${world.zhMsg}"]`).getByText("The updated contact card and voice-to-text notes are ready"),
      ).toBeVisible();
      await expect(
        page.locator(`article[data-message-id="${world.jaReply}"]`).getByText("Confirmed! I'll check the dark mode contrast as well."),
      ).toBeVisible();
      await expect(page.locator(`article[data-message-id="${world.untranslated}"]`)).toBeVisible();
    },
    actions: async ({ page, expect, world }) => {
      const targetMsg = page.locator(`article[data-message-id="${world.untranslated}"]`);
      const translateBtn = targetMsg.getByRole("button", { name: "Translate" });
      await translateBtn.focus();
      await expect(translateBtn).toBeVisible();
    },
  },
  {
    name: "message-translation-menu-and-voice",
    route: "chat",
    description:
      "Inline translation language picker menu open on a translated message alongside an untranscribed voice note showing the Transcribe & translate prompt.",
    viewports: ["desktop"],
    setup: messageTranslationMenuWorld,
    target: (world) => ({ account: ACCOUNT.id, thread: world.group }),
    ready: async ({ page, expect, world }) => {
      await expect(page.locator(`article[data-message-id="${world.translatedMsg}"]`).getByText("我订好了车站旁边那家店")).toBeVisible();
      await expect(page.locator(`article[data-message-id="${world.voiceMsg}"]`)).toBeVisible();
    },
    actions: async ({ page, expect, world }) => {
      const voiceArticle = page.locator(`article[data-message-id="${world.voiceMsg}"]`);
      await voiceArticle.hover();
      await voiceArticle.getByRole("button", { name: "Translate" }).click();
      await expect(voiceArticle.getByRole("button", { name: "Transcribe & translate" })).toBeVisible();
      // Wait for MessageScroller to follow the expanded voice note to the bottom before
      // clicking the picker trigger so it is already stationary inside `.messages` and
      // clicking causes no scroll.
      await expect(page.locator(".jump-to-latest")).toHaveAttribute("data-active", "false");
      await expect
        .poll(() =>
          page.evaluate(() => {
            const el = document.querySelector(".messages");
            if (!el) return Number.POSITIVE_INFINITY;
            return el.scrollHeight - el.scrollTop - el.clientHeight;
          }),
        )
        .toBeLessThanOrEqual(2);
      const translatedArticle = page.locator(`article[data-message-id="${world.translatedMsg}"]`);
      const langButton = translatedArticle.getByRole("button", { name: /Translation language:/ });
      await expect(langButton).toBeInViewport();
      await langButton.click();
      await expect(page.getByRole("menu", { name: "Translation languages" })).toBeVisible();
      await expect(voiceArticle.getByRole("button", { name: "Transcribe & translate" })).toBeInViewport();
      await expect(page.locator(".jump-to-latest")).toHaveAttribute("data-active", "false");
      await expect
        .poll(() =>
          page.evaluate((msgId) => {
            const btn = document.querySelector(`article[data-message-id="${msgId}"] .translation-lang-btn`);
            const menu = document.querySelector('[role="menu"]');
            const scroller = document.querySelector(".messages");
            if (!btn || !menu || !scroller) return false;
            const br = btn.getBoundingClientRect();
            const mr = menu.getBoundingClientRect();
            const sr = scroller.getBoundingClientRect();
            const anchoredBelow = Math.abs(mr.top - (br.bottom + 5)) <= 2;
            const anchoredAbove = Math.abs(mr.bottom - (br.top - 5)) <= 2;
            return br.top >= sr.top && br.bottom <= sr.bottom && mr.top >= sr.top && mr.bottom <= sr.bottom && (anchoredBelow || anchoredAbove);
          }, world.translatedMsg),
        )
        .toBe(true);
    },
  },
];
