import { Channel, invoke } from "@tauri-apps/api/core";
import {
  NativeCallError,
  type CallEvent,
  type CallSnapshot,
  type CallTrack,
  type CallType,
  type NativeCallAnswerOptions,
  type NativeCallDialOptions,
  type NativeCallJoinOptions,
  type NativeCallVideoRotationDegrees,
  type NativeWeChatClient,
} from "@agent-wechat/shared";
import type {
  CallDeviceSelection,
  CallDevicesSnapshot,
  CallSessionTransport,
  CallTransportCallbacks,
  LocalPreviewSurface,
  RemoteVideoFrame,
} from "./media-backend.ts";

export type DesktopCallPacket =
  | { type: "event"; event: CallEvent }
  | { type: "tracksSynced"; tracks: CallTrack[] }
  | {
      type: "remoteFrame";
      trackId: number;
      participantId?: string;
      rotationDegrees: number;
      jpeg: string;
    }
  | { type: "localJpeg"; jpeg: string }
  | { type: "trackCleared"; trackId: number }
  | {
      type: "levels";
      micLevel: number;
      speakerLevel: number;
      trackLevels: Record<number, number>;
    }
  | { type: "mediaError"; code: string; message?: string }
  | { type: "osCallAlert"; callId: string | null }
  | { type: "disconnected"; code: string };

export type DesktopPreviewPacket =
  | { type: "frame"; jpeg: string }
  | { type: "ended" };

export function decodeBase64Bytes(base64: string): Uint8Array {
  const fromBase64 = (Uint8Array as unknown as { fromBase64?: (input: string) => Uint8Array })
    .fromBase64;
  if (typeof fromBase64 === "function") {
    return fromBase64(base64);
  }
  const binary = atob(base64);
  const bytes = new Uint8Array(binary.length);
  for (let i = 0; i < binary.length; i += 1) {
    bytes[i] = binary.charCodeAt(i);
  }
  return bytes;
}

function normalizeRotation(degrees: number): NativeCallVideoRotationDegrees {
  if (degrees === 90 || degrees === 180 || degrees === 270) return degrees;
  return 0;
}

export type RawVideoPayload = ArrayBuffer | Uint8Array | number[];
export type BinaryCallVideoFrame =
  | { type: "remoteFrame"; frame: RemoteVideoFrame }
  | { type: "localJpeg"; jpegBytes: Uint8Array };

const participantDecoder = new TextDecoder("utf-8", { fatal: true, ignoreBOM: true });

function rawVideoBytes(raw: RawVideoPayload): Uint8Array | undefined {
  if (raw instanceof Uint8Array) return raw;
  if (raw instanceof ArrayBuffer) return new Uint8Array(raw);
  if (Array.isArray(raw)) return Uint8Array.from(raw);
  return undefined;
}

function isDocumentVisible(): boolean {
  return typeof document === "undefined" ? true : !document.hidden;
}

/** Decode the little-endian desktop video header without copying its JPEG payload. */
export function decodeBinaryCallVideoFrame(raw: RawVideoPayload): BinaryCallVideoFrame | undefined {
  const bytes = rawVideoBytes(raw);
  if (!bytes || bytes.length < 2) return undefined;
  if (bytes[0] === 2) return { type: "localJpeg", jpegBytes: bytes.subarray(1) };
  if (bytes[0] !== 1 || bytes.length <= 8) return undefined;
  const rotationCode = bytes[1];
  if (rotationCode > 3) return undefined;
  const view = new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength);
  const jpegOffset = 8 + view.getUint16(6, true);
  if (jpegOffset >= bytes.length) return undefined;
  let participantId: string;
  try {
    participantId = participantDecoder.decode(bytes.subarray(8, jpegOffset));
  } catch {
    return undefined;
  }
  return {
    type: "remoteFrame",
    frame: {
      trackId: view.getUint32(2, true),
      ...(participantId ? { participantId } : {}),
      rotationDegrees: normalizeRotation(rotationCode * 90),
      jpegBytes: bytes.subarray(jpegOffset),
    },
  };
}

function toCallError(error: unknown): NativeCallError {
  if (error instanceof NativeCallError) return error;
  const raw = typeof error === "string" ? error : error instanceof Error ? error.message : String(error);
  const code = raw.trim() || "request_failed";
  return new NativeCallError(code, code === "outcome_unknown");
}

export type DesktopInvokeFn = <T>(cmd: string, args?: Record<string, unknown>) => Promise<T>;
export type DesktopChannelFactory<T> = () => Channel<T>;

/**
 * Tauri IPC transport implementing `CallSessionTransport` over the Rust
 * `wechat-call-client` + `wechat-audio` + bundled FFmpeg backend.
 */
export class DesktopCallTransport implements CallSessionTransport {
  readonly kind = "desktop" as const;
  private readonly connectionId: string;
  private readonly account: string;
  private readonly client: Pick<NativeWeChatClient, "callSnapshot">;
  private readonly invokeFn: DesktopInvokeFn;
  private readonly createCallChannel: DesktopChannelFactory<DesktopCallPacket>;
  private readonly createPreviewChannel: DesktopChannelFactory<DesktopPreviewPacket>;
  private readonly createVideoChannel: DesktopChannelFactory<RawVideoPayload>;
  private readonly createPreviewVideoChannel: DesktopChannelFactory<RawVideoPayload>;
  private videoFramesEnabled = true;
  private clearedTracks = new Set<number>();
  private sessionSeq = 0;
  private activeSession = 0;
  private attachSeq = 0;
  private activeCallId: string | null = null;
  private nativeSessionId: number | null = null;
  private callbacks: CallTransportCallbacks | null = null;
  private hostFullscreenActive = false;
  private videoAckScheduled = false;
  private videoAckRafId: number | null = null;
  private videoAckGen = 0;
  private videoVisibilitySeq = 0;
  private detachVisibilityListener: (() => void) | null = null;

  constructor(
    connectionId: string,
    account: string,
    client: Pick<NativeWeChatClient, "callSnapshot">,
    options?: {
      invoke?: DesktopInvokeFn;
      createCallChannel?: DesktopChannelFactory<DesktopCallPacket>;
      createPreviewChannel?: DesktopChannelFactory<DesktopPreviewPacket>;
      createVideoChannel?: DesktopChannelFactory<RawVideoPayload>;
      createPreviewVideoChannel?: DesktopChannelFactory<RawVideoPayload>;
    },
  ) {
    this.connectionId = connectionId;
    this.account = account;
    this.client = client;
    this.invokeFn = options?.invoke ?? invoke;
    this.createCallChannel = options?.createCallChannel ?? (() => new Channel<DesktopCallPacket>());
    this.createPreviewChannel =
      options?.createPreviewChannel ?? (() => new Channel<DesktopPreviewPacket>());
    this.createVideoChannel = options?.createVideoChannel ?? (() => new Channel<RawVideoPayload>());
    this.createPreviewVideoChannel =
      options?.createPreviewVideoChannel ?? (() => new Channel<RawVideoPayload>());
  }

  probe(signal?: AbortSignal): Promise<CallSnapshot> {
    return this.client.callSnapshot(this.account, signal);
  }

  async connect(callbacks: CallTransportCallbacks): Promise<Extract<CallEvent, { type: "hello" }>> {
    this.disconnect();
    const session = ++this.sessionSeq;
    this.activeSession = session;
    this.activeCallId = null;
    this.videoVisibilitySeq = 0;
    this.callbacks = callbacks;
    this.videoFramesEnabled = true;
    const clearedTracks = new Set<number>();
    this.clearedTracks = clearedTracks;

    // Binary and control messages ride separate Tauri channels and can arrive out of order.
    const videoChannel = this.createVideoChannel();
    videoChannel.onmessage = (raw) => {
      if (this.activeSession !== session || this.callbacks !== callbacks || !this.videoFramesEnabled) {
        return;
      }
      const packet = decodeBinaryCallVideoFrame(raw);
      if (!packet) return;
      if (packet.type === "remoteFrame") {
        if (!clearedTracks.has(packet.frame.trackId)) {
          callbacks.onRemoteFrame(packet.frame);
        }
      } else {
        callbacks.onLocalJpeg(packet.jpegBytes);
      }
      this.scheduleVideoAck(session);
    };

    const channel = this.createCallChannel();
    channel.onmessage = (packet) => {
      if (this.activeSession !== session || this.callbacks !== callbacks) return;
      switch (packet.type) {
        case "event":
          if (packet.event.type === "track.added" || packet.event.type === "track.updated") {
            clearedTracks.delete(packet.event.track.id);
          } else if (
            packet.event.type === "call.state" &&
            packet.event.call.ownedByThisClient &&
            packet.event.call.state !== "ended" &&
            packet.event.call.state !== "uncertain"
          ) {
            this.activeCallId = packet.event.call.callId;
            if (packet.event.call.callType === "video" && packet.event.call.state !== "ending") {
              this.videoFramesEnabled = true;
            }
          }
          callbacks.onEvent(packet.event);
          break;
        case "tracksSynced":
          for (const track of packet.tracks) {
            clearedTracks.delete(track.id);
          }
          callbacks.onTracksSynced(packet.tracks);
          break;
        case "remoteFrame":
          if (!this.videoFramesEnabled) break;
          if (!clearedTracks.has(packet.trackId)) {
            callbacks.onRemoteFrame({
              trackId: packet.trackId,
              ...(packet.participantId ? { participantId: packet.participantId } : {}),
              rotationDegrees: normalizeRotation(packet.rotationDegrees),
              jpegBytes: decodeBase64Bytes(packet.jpeg),
            });
          }
          this.scheduleVideoAck(session);
          break;
        case "localJpeg":
          if (!this.videoFramesEnabled) break;
          callbacks.onLocalJpeg(decodeBase64Bytes(packet.jpeg));
          this.scheduleVideoAck(session);
          break;
        case "trackCleared":
          clearedTracks.add(packet.trackId);
          callbacks.onTrackCleared(packet.trackId);
          break;
        case "levels":
          callbacks.onLevels({
            micLevel: packet.micLevel,
            speakerLevel: packet.speakerLevel,
            trackLevels: packet.trackLevels ?? {},
          });
          break;
        case "mediaError":
          callbacks.onMediaError(packet.code, packet.message);
          break;
        case "osCallAlert":
          callbacks.onOsCallAlert?.(packet.callId);
          break;
        case "disconnected":
          this.cancelVideoAck();
          this.cleanupVisibilityListener();
          this.attachSeq += 1;
          this.videoFramesEnabled = false;
          this.activeSession = 0;
          this.activeCallId = null;
          this.nativeSessionId = null;
          this.callbacks = null;
          this.exitHostFullscreenIfOwned();
          callbacks.onDisconnected(packet.code);
          break;
      }
    };

    const initialVisible = isDocumentVisible();
    try {
      const response = await this.invokeFn<{
        sessionId: number;
        hello: Extract<CallEvent, { type: "hello" }>;
      }>("call_connect", {
        connectionId: this.connectionId,
        accountId: this.account,
        channel,
        videoChannel,
        videoVisible: initialVisible,
      });
      if (this.activeSession !== session) {
        void this.invokeFn("call_disconnect", {
          connectionId: this.connectionId,
          accountId: this.account,
          sessionId: response.sessionId,
        }).catch(() => {});
        throw new NativeCallError("closed");
      }
      this.nativeSessionId = response.sessionId;
      this.installVisibilityListener(session);
      const currentVisible = isDocumentVisible();
      if (currentVisible !== initialVisible) {
        this.setVideoVisible(currentVisible);
      }
      return response.hello;
    } catch (error) {
      if (this.activeSession === session) {
        this.cleanupVisibilityListener();
        this.activeSession = 0;
        this.nativeSessionId = null;
        this.callbacks = null;
      }
      throw toCallError(error);
    }
  }

  disconnect(): void {
    this.cancelVideoAck();
    this.cleanupVisibilityListener();
    this.attachSeq += 1;
    this.videoFramesEnabled = false;
    const wasActive = this.activeSession !== 0;
    const sessionId = this.nativeSessionId;
    this.activeSession = 0;
    this.activeCallId = null;
    this.nativeSessionId = null;
    this.callbacks = null;
    this.exitHostFullscreenIfOwned();
    if (wasActive && sessionId !== null) {
      void this.invokeFn("call_disconnect", {
        connectionId: this.connectionId,
        accountId: this.account,
        sessionId,
      }).catch(() => {});
    }
  }

  setVideoVisible(visible: boolean): void {
    if (this.activeSession === 0) return;
    if (!visible) {
      this.cancelVideoAck();
    }
    const seq = ++this.videoVisibilitySeq;
    void this.invokeFn("call_set_video_visible", {
      connectionId: this.connectionId,
      accountId: this.account,
      visible,
      seq,
    }).catch(() => {});
  }

  private installVisibilityListener(session: number): void {
    this.cleanupVisibilityListener();
    if (typeof document === "undefined" || typeof document.addEventListener !== "function") {
      return;
    }
    const onVisibilityChange = () => {
      if (this.activeSession !== session) return;
      this.setVideoVisible(!document.hidden);
    };
    document.addEventListener("visibilitychange", onVisibilityChange);
    this.detachVisibilityListener = () => {
      document.removeEventListener("visibilitychange", onVisibilityChange);
    };
  }

  private cleanupVisibilityListener(): void {
    this.detachVisibilityListener?.();
    this.detachVisibilityListener = null;
  }

  async listDevices(): Promise<CallDevicesSnapshot> {
    try {
      return await this.invokeFn<CallDevicesSnapshot>("call_devices");
    } catch {
      return {
        audioInputs: [],
        audioOutputs: [],
        videoInputs: [],
        permissionState: "unknown",
        supportsOutputSelection: true,
      };
    }
  }

  async startLocalPreview(cameraId?: string): Promise<LocalPreviewSurface> {
    const listeners = new Set<(jpegBytes: Uint8Array) => void>();
    let stopped = false;
    let generation: number | null = null;
    let previewAckScheduled = false;
    let previewAckPending = false;
    let previewAckRafId: number | null = null;
    let previewAckGen = 0;
    let detachPreviewVisibility: (() => void) | null = null;

    const cancelPreviewAck = () => {
      previewAckGen += 1;
      previewAckPending = false;
      previewAckScheduled = false;
      if (previewAckRafId !== null && typeof cancelAnimationFrame === "function") {
        cancelAnimationFrame(previewAckRafId);
      }
      previewAckRafId = null;
    };

    const cleanupPreview = () => {
      stopped = true;
      listeners.clear();
      cancelPreviewAck();
      detachPreviewVisibility?.();
      detachPreviewVisibility = null;
    };

    const schedulePreviewAck = () => {
      if (stopped) return;
      if (generation === null) {
        previewAckPending = true;
        return;
      }
      if (previewAckScheduled) return;
      previewAckScheduled = true;
      const ackGen = previewAckGen;
      const targetGeneration = generation;
      const sendAck = () => {
        if (previewAckGen !== ackGen || stopped) return;
        previewAckScheduled = false;
        previewAckRafId = null;
        void this.invokeFn("call_preview_ack", { generation: targetGeneration }).catch(() => {});
      };
      if (typeof requestAnimationFrame === "function") {
        previewAckRafId = requestAnimationFrame(sendAck);
      } else {
        queueMicrotask(sendAck);
      }
    };

    const deliver = (bytes: Uint8Array) => {
      if (stopped) return;
      for (const listener of listeners) {
        listener(bytes);
      }
      schedulePreviewAck();
    };

    const channel = this.createPreviewChannel();
    const videoChannel = this.createPreviewVideoChannel();
    channel.onmessage = (packet) => {
      if (packet.type === "ended") {
        cleanupPreview();
      } else if (!stopped) {
        deliver(decodeBase64Bytes(packet.jpeg));
      }
    };
    videoChannel.onmessage = (raw) => {
      if (stopped) return;
      const bytes = rawVideoBytes(raw);
      if (bytes && bytes.length > 0) deliver(bytes);
    };

    const initialVisible = isDocumentVisible();
    try {
      generation = await this.invokeFn<number>("call_preview_start", {
        cameraId: cameraId ?? null,
        channel,
        videoChannel,
        visible: initialVisible,
      });
    } catch (error) {
      cleanupPreview();
      throw toCallError(error);
    }

    if (!stopped && previewAckPending) {
      previewAckPending = false;
      schedulePreviewAck();
    }

    if (
      !stopped &&
      typeof document !== "undefined" &&
      typeof document.addEventListener === "function"
    ) {
      const targetGeneration = generation;
      let previewVisibilitySeq = 0;
      const pushPreviewVisible = (visible: boolean) => {
        if (!visible) {
          cancelPreviewAck();
        }
        const seq = ++previewVisibilitySeq;
        void this.invokeFn("call_preview_set_visible", {
          generation: targetGeneration,
          visible,
          seq,
        }).catch(() => {});
      };
      const onVisibilityChange = () => {
        if (stopped) return;
        pushPreviewVisible(!document.hidden);
      };
      document.addEventListener("visibilitychange", onVisibilityChange);
      detachPreviewVisibility = () => {
        document.removeEventListener("visibilitychange", onVisibilityChange);
      };
      const currentVisible = isDocumentVisible();
      if (currentVisible !== initialVisible) {
        pushPreviewVisible(currentVisible);
      }
    }

    const activeGeneration = generation;
    return {
      subscribeJpeg: (listener) => {
        if (!stopped) listeners.add(listener);
        return () => {
          listeners.delete(listener);
        };
      },
      stop: () => {
        if (stopped) return;
        cleanupPreview();
        void this.invokeFn("call_preview_stop", { generation: activeGeneration }).catch(() => {});
      },
    };
  }

  async dialDirect(
    requestId: string,
    contactId: string,
    options: NativeCallDialOptions,
    devices?: CallDeviceSelection,
  ): Promise<{ callId: string }> {
    if (options.callType === "video" && options.cameraEnabled !== false) {
      this.videoFramesEnabled = true;
    }
    try {
      const res = await this.invokeFn<{ callId: string }>("call_dial", {
        connectionId: this.connectionId,
        accountId: this.account,
        requestId,
        contactId,
        options,
        devices: devices ?? {},
      });
      this.activeCallId = res.callId;
      return res;
    } catch (error) {
      throw toCallError(error);
    }
  }

  async startConference(
    requestId: string,
    groupId: string,
    invitees: string[],
    options: NativeCallDialOptions,
    devices?: CallDeviceSelection,
  ): Promise<{ callId: string }> {
    if (options.callType === "video" && options.cameraEnabled !== false) {
      this.videoFramesEnabled = true;
    }
    try {
      const res = await this.invokeFn<{ callId: string }>("call_conference_start", {
        connectionId: this.connectionId,
        accountId: this.account,
        requestId,
        groupId,
        invitees,
        options,
        devices: devices ?? {},
      });
      this.activeCallId = res.callId;
      return res;
    } catch (error) {
      throw toCallError(error);
    }
  }

  async joinConference(
    requestId: string,
    invitationId: string,
    invitationRevision: number,
    options: NativeCallJoinOptions,
    devices?: CallDeviceSelection,
  ): Promise<{ callId: string }> {
    if (options.cameraEnabled === true) {
      this.videoFramesEnabled = true;
    }
    try {
      const res = await this.invokeFn<{ callId: string }>("call_conference_join", {
        connectionId: this.connectionId,
        accountId: this.account,
        requestId,
        invitationId,
        invitationRevision,
        options,
        devices: devices ?? {},
      });
      this.activeCallId = res.callId;
      return res;
    } catch (error) {
      throw toCallError(error);
    }
  }

  async answer(
    requestId: string,
    callId: string,
    expectedRevision: number,
    callType: CallType,
    options: NativeCallAnswerOptions,
    devices?: CallDeviceSelection,
  ): Promise<void> {
    this.activeCallId = callId;
    if (callType === "video" && options.cameraEnabled !== false) {
      this.videoFramesEnabled = true;
    }
    try {
      await this.invokeFn("call_answer", {
        connectionId: this.connectionId,
        accountId: this.account,
        requestId,
        callId,
        expectedRevision,
        options,
        devices: devices ?? {},
      });
    } catch (error) {
      throw toCallError(error);
    }
  }

  async attachConnectedMedia(
    callId: string,
    callType: CallType,
    initialMuted: boolean,
    initialCameraEnabled: boolean,
    devices: CallDeviceSelection,
    speakerMuted: boolean,
  ): Promise<void> {
    const session = this.activeSession;
    const attachId = ++this.attachSeq;
    this.activeCallId = callId;
    this.videoFramesEnabled = true;
    this.clearedTracks.clear();
    try {
      await this.invokeFn("call_attach_media", {
        connectionId: this.connectionId,
        accountId: this.account,
        callId,
        callType,
        initialMuted,
        initialCameraEnabled,
        devices,
        speakerMuted,
      });
    } catch (error) {
      if (this.activeSession !== session || this.attachSeq !== attachId) return;
      // Rust emits a structured `mediaError` packet before rejecting AttachMedia; only
      // emit a fallback here for IPC/pre-actor rejections so we don't clobber the code.
      const callError = toCallError(error);
      if (
        callError.code !== "media_attach_failed" &&
        callError.code !== "missing_owner_token" &&
        callError.code !== "unsupported"
      ) {
        this.callbacks?.onMediaError(callError.code);
      }
    }
  }

  async reject(requestId: string, callId: string, expectedRevision: number): Promise<void> {
    try {
      await this.invokeFn("call_reject", {
        connectionId: this.connectionId,
        accountId: this.account,
        requestId,
        callId,
        expectedRevision,
      });
    } catch (error) {
      throw toCallError(error);
    }
  }

  async invite(requestId: string, callId: string, contactIds: string[]): Promise<void> {
    try {
      await this.invokeFn("call_invite", {
        connectionId: this.connectionId,
        accountId: this.account,
        requestId,
        callId,
        contactIds,
      });
    } catch (error) {
      throw toCallError(error);
    }
  }

  async setMute(requestId: string, callId: string, muted: boolean): Promise<void> {
    try {
      await this.invokeFn("call_set_mute", {
        connectionId: this.connectionId,
        accountId: this.account,
        requestId,
        callId,
        muted,
      });
    } catch (error) {
      throw toCallError(error);
    }
  }

  async setCamera(requestId: string, callId: string, enabled: boolean): Promise<void> {
    try {
      await this.invokeFn("call_set_camera", {
        connectionId: this.connectionId,
        accountId: this.account,
        requestId,
        callId,
        enabled,
      });
    } catch (error) {
      throw toCallError(error);
    }
  }

  async setPreConnectCamera(
    callId: string,
    enabled: boolean,
    devices: CallDeviceSelection,
  ): Promise<void> {
    if (enabled) {
      this.videoFramesEnabled = true;
    }
    try {
      await this.invokeFn("call_set_early_camera", {
        connectionId: this.connectionId,
        accountId: this.account,
        callId,
        enabled,
        devices,
      });
    } catch (error) {
      throw toCallError(error);
    }
  }

  setSpeakerMuted(muted: boolean): void {
    void this.invokeFn("call_set_speaker_muted", {
      connectionId: this.connectionId,
      accountId: this.account,
      muted,
    }).catch(() => {});
  }

  async switchDevices(selection: CallDeviceSelection): Promise<void> {
    try {
      await this.invokeFn("call_switch_devices", {
        connectionId: this.connectionId,
        accountId: this.account,
        selection,
      });
    } catch (error) {
      throw toCallError(error);
    }
  }

  async end(
    type: "call.cancel" | "call.hangup",
    requestId: string,
    callId: string,
    expectedRevision: number,
  ): Promise<void> {
    try {
      await this.invokeFn("call_end", {
        connectionId: this.connectionId,
        accountId: this.account,
        kind: type,
        requestId,
        callId,
        expectedRevision,
      });
    } catch (error) {
      throw toCallError(error);
    }
  }

  stopLocalMedia(callId?: string): void {
    const matchesActive = !callId || !this.activeCallId || callId === this.activeCallId;
    if (matchesActive) {
      this.videoFramesEnabled = false;
      this.cancelVideoAck();
    }
    void this.invokeFn("call_stop_local_media", {
      connectionId: this.connectionId,
      accountId: this.account,
      ...(callId ? { callId } : {}),
    }).catch(() => {});
  }

  stopMedia(callId?: string): void {
    const matchesActive = !callId || !this.activeCallId || callId === this.activeCallId;
    if (matchesActive) {
      this.attachSeq += 1;
      this.videoFramesEnabled = false;
      this.activeCallId = null;
      this.cancelVideoAck();
      this.exitHostFullscreenIfOwned();
    }
    void this.invokeFn("call_stop_media", {
      connectionId: this.connectionId,
      accountId: this.account,
      ...(callId ? { callId } : {}),
    }).catch(() => {});
  }

  private scheduleVideoAck(session: number): void {
    if (this.videoAckScheduled) return;
    this.videoAckScheduled = true;
    const gen = this.videoAckGen;
    const sendAck = () => {
      if (this.videoAckGen !== gen) return;
      this.videoAckScheduled = false;
      this.videoAckRafId = null;
      if (this.activeSession !== session) return;
      void this.invokeFn("call_video_ack", {
        connectionId: this.connectionId,
        accountId: this.account,
      }).catch(() => {});
    };
    if (typeof requestAnimationFrame === "function") {
      this.videoAckRafId = requestAnimationFrame(sendAck);
    } else {
      queueMicrotask(sendAck);
    }
  }

  private cancelVideoAck(): void {
    this.videoAckGen += 1;
    if (this.videoAckRafId !== null && typeof cancelAnimationFrame === "function") {
      cancelAnimationFrame(this.videoAckRafId);
    }
    this.videoAckRafId = null;
    this.videoAckScheduled = false;
  }

  async setFullscreen(enabled: boolean): Promise<boolean> {
    if (!enabled && !this.hostFullscreenActive) {
      return false;
    }
    try {
      const actual = await this.invokeFn<boolean>("call_set_fullscreen", { enabled });
      this.hostFullscreenActive = enabled ? actual : false;
      return actual;
    } catch {
      return false;
    }
  }

  private exitHostFullscreenIfOwned(): void {
    if (!this.hostFullscreenActive) return;
    this.hostFullscreenActive = false;
    void this.invokeFn("call_set_fullscreen", { enabled: false }).catch(() => {});
  }
}
