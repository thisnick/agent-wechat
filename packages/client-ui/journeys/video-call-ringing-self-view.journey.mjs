// Temporary PR demo journey: ringing full-stage self-view, pre-connect camera toggle, and transition to connected PiP.
import { readFile } from "node:fs/promises";
import { ACCOUNT } from "../scenes/accounts.mjs";
import { encodeWxcmJpeg, prepareCallScene, standardWorld } from "../scenes/scenes.mjs";

const CALL_ID = "video-ring-demo-1";

export default {
  description: "Dialing a video call opens full-stage local self-view while ringing, lets you toggle the camera before connect, and moves self-view to the corner once connected.",
  viewport: "desktop",
  setup: standardWorld,
  route: "chat",
  target: (world) => ({ account: ACCOUNT.id, thread: world.mei }),
  prepare: async ({ page, world }) => {
    const cover = await readFile(
      new URL("../../../docs/demo/gallery/fixtures/media/afternoon-walk.jpg", import.meta.url),
    );
    const remoteTrack = {
      id: 21,
      generation: 1,
      media: "video",
      direction: "receive",
      participantId: "p-mei",
      format: { codec: "jpeg", mode: "transcoded", maxWidth: 640, maxHeight: 480, maxFps: 15 },
      active: true,
    };
    world.callScene = await prepareCallScene(page, {
      videoTracks: [remoteTrack],
      mediaFrames: [encodeWxcmJpeg(21, 1, cover)],
      onDial: () => ({
        callId: CALL_ID,
        revision: 2,
        kind: "direct",
        callType: "video",
        direction: "outgoing",
        state: "ringing",
        ownedByThisClient: true,
        controls: [],
      }),
    });
  },
  ready: async ({ page, expect }) => {
    await expect(page.getByRole("button", { name: "Video call", exact: true })).toBeEnabled();
  },
  run: async ({ page, expect, world, video }) => {
    await video.chapter("Dialing a video call", "Local camera preview opens immediately while ringing");
    await video.caption("Open the pre-call check and start a video call with Mei");
    await page.getByRole("button", { name: "Video call", exact: true }).click();
    await expect(page.getByRole("dialog", { name: "Video call with Mei Chen" })).toBeVisible();
    await video.pause(700);
    await page.getByRole("button", { name: "Start video call" }).click();

    const dialog = page.getByRole("dialog", { name: "Call with Mei Chen" });
    await expect(dialog).toBeVisible();
    await expect(dialog.locator(".call-direct-stage.is-ringing-self-view")).toBeVisible();
    await expect(dialog.getByText("Preview only · not sent until connected")).toBeVisible();
    await expect
      .poll(() => dialog.locator("video.call-local-video").evaluate((v) => v.readyState))
      .toBeGreaterThanOrEqual(2);
    await video.caption("Full-stage self-view stays local until the peer answers");
    await video.pause(1500);

    await video.chapter("Toggle camera while ringing", "Turn the camera off and back on before connecting");
    await video.caption("Turning the camera off while ringing falls back to the peer card");
    await dialog.getByRole("button", { name: "Camera on" }).click();
    await expect(dialog.getByRole("button", { name: "Camera off" })).toBeVisible();
    await expect(dialog.locator(".call-preview-status-pill")).toHaveCount(0);
    await video.pause(1300);

    await video.caption("Turning the camera back on restores full-stage preview right away");
    await dialog.getByRole("button", { name: "Camera off" }).click();
    await expect(dialog.getByRole("button", { name: "Camera on" })).toBeVisible();
    await expect(dialog.locator(".call-direct-stage.is-ringing-self-view")).toBeVisible();
    await expect
      .poll(() => dialog.locator("video.call-local-video").evaluate((v) => v.readyState))
      .toBeGreaterThanOrEqual(2);
    await video.pause(1200);

    await video.chapter("Call connects", "Remote video takes the stage and self-view moves to the corner");
    await video.caption("Once Mei answers, the preview badge clears and remote video appears");
    world.callScene.sendCallState({
      callId: CALL_ID,
      revision: 3,
      kind: "direct",
      callType: "video",
      direction: "outgoing",
      state: "connected",
      ownedByThisClient: true,
      controls: [],
    });
    await expect(dialog.locator("canvas.call-video-canvas")).toBeVisible();
    await expect
      .poll(() => dialog.locator("canvas.call-video-canvas").evaluate((el) => el.width))
      .toBeGreaterThan(0);
    await expect(dialog.locator(".call-self-view")).toBeVisible();
    await expect(dialog.locator(".call-preview-status-pill")).toHaveCount(0);
    await video.pause(1800);
    await video.caption(null);
  },
};
