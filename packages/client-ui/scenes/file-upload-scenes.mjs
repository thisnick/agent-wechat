import { WECHAT_APP_SUBTYPE, WECHAT_MESSAGE_TYPE } from "@agent-wechat/shared";
import { ACCOUNT } from "./accounts.mjs";
import { standardWorld } from "./shared.mjs";

/** The standard world, then an upload notice from Mei whose file hasn't arrived yet. */
async function uploadWorld(sim) {
  const world = await standardWorld(sim);
  await sim.advance(30);
  await sim.media(world.mei, "file_upload_notice");
  await sim.settled(world.mei, 6);
  const mei = await sim.messages(world.mei);
  const notice = mei.find((m) => m.type === WECHAT_MESSAGE_TYPE.APP && m.appMessageType === WECHAT_APP_SUBTYPE.FILE_UPLOAD_NOTICE);
  if (!notice) throw new Error("The upload notice was not saved");
  return { ...world, notice: notice.id };
}

export const fileUploadScenes = [
  {
    name: "file-upload-pending",
    route: "chat",
    description:
      "A file the sender is still uploading: a file card with its size and Uploading…, without actions, and the chat-list preview [File] and the file name, as in WeChat.",
    viewports: ["desktop"],
    setup: uploadWorld,
    target: (world) => ({ account: ACCOUNT.id, thread: world.mei }),
    ready: async ({ page, expect, world }) => {
      const card = page.locator(`article[data-message-id="${world.notice}"] .summary-file-upload`);
      await expect(card).toBeVisible();
      await expect(card.getByText("simulator-note.txt")).toBeVisible();
      await expect(card.getByText("1 KB · Uploading…")).toBeVisible();
      await expect(page.locator(`article[data-message-id="${world.notice}"] .media-download`)).toHaveCount(0);
      await expect(page.getByText("[File] simulator-note.txt").first()).toBeVisible();
    },
  },
];
