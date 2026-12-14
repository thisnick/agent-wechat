import assert from "node:assert/strict";
import test from "node:test";
import { CallController } from "../src/calls/call-controller.ts";
import {
  DEVICES_STORAGE_KEY,
  listAvailableCallDevices,
  readSavedCallDevices,
  readSkipVideoPreview,
  SKIP_PREVIEW_STORAGE_KEY,
  subscribeCallPreferences,
  writeSavedCallDevices,
  writeSkipVideoPreview,
} from "../src/calls/call-preferences.ts";
import { EMPTY_CALL_DEVICES } from "../src/calls/media-backend.ts";

function installMemoryStorage() {
  const prev = globalThis.localStorage;
  const map = new Map();
  globalThis.localStorage = {
    getItem: (key) => map.get(String(key)) ?? null,
    setItem: (key, value) => {
      map.set(String(key), String(value));
    },
    removeItem: (key) => {
      map.delete(String(key));
    },
    clear: () => map.clear(),
  };
  return {
    map,
    restore() {
      if (prev === undefined) delete globalThis.localStorage;
      else globalThis.localStorage = prev;
    },
  };
}

function makeFakeController() {
  let callbacks = null;
  const transport = {
    kind: "browser",
    connect(cbs) {
      callbacks = cbs;
      callbacks.onConnected();
      callbacks.onEvent({
        type: "hello",
        protocolVersion: 3,
        clientId: "client-pref",
        capabilities: {
          directAudio: true,
          directVideo: true,
          conferenceCreate: false,
          conferenceJoin: false,
          conferenceInvite: false,
          conferenceVideo: false,
        },
        availability: { busy: false, ownedByThisClient: false },
        currentOffer: null,
        currentPendingOffer: null,
        currentCall: null,
        audioFormat: { sampleRate: 16000, channels: 1, frameMs: 20 },
        conferenceInvitations: [],
      });
    },
    send() {},
    disconnect() {},
    async switchDevices() {},
  };
  const media = {
    kind: "browser",
    async listDevices() {
      return { ...EMPTY_CALL_DEVICES, supportsOutputSelection: true };
    },
    async startPreview() {},
    async stopPreview() {},
    async startCapture() {},
    async stopCapture() {},
    async setMuted() {},
    async setCameraEnabled() {},
    async setDevices() {},
    setAudioMuted() {},
    async dispose() {},
  };
  const ringtone = {
    setCue() {},
    setMuted() {},
    dispose() {},
  };
  return new CallController({
    endpoint: "http://127.0.0.1:6174",
    accountId: "acc-1",
    token: "tok",
    transport,
    media,
    ringtone,
  });
}

test("skipVideoPreview persists to localStorage and notifies subscribers", () => {
  const storage = installMemoryStorage();
  const seen = [];
  const unsubscribe = subscribeCallPreferences((patch) => seen.push(patch));
  try {
    assert.equal(readSkipVideoPreview(), false);
    writeSkipVideoPreview(true);
    assert.equal(storage.map.get(SKIP_PREVIEW_STORAGE_KEY), "1");
    assert.equal(readSkipVideoPreview(), true);

    writeSkipVideoPreview(false);
    assert.equal(storage.map.has(SKIP_PREVIEW_STORAGE_KEY), false);
    assert.equal(readSkipVideoPreview(), false);

    assert.deepEqual(seen, [{ skipVideoPreview: true }, { skipVideoPreview: false }]);

    unsubscribe();
    writeSkipVideoPreview(true);
    assert.equal(seen.length, 2, "unsubscribed listener must stop receiving updates");
  } finally {
    unsubscribe();
    storage.restore();
  }
});

test("saved call devices merge patches, clear empty strings to default, and recover from bad JSON", () => {
  const storage = installMemoryStorage();
  const seen = [];
  const unsubscribe = subscribeCallPreferences((patch) => seen.push(patch));
  try {
    storage.map.set(DEVICES_STORAGE_KEY, "{not valid json");
    assert.deepEqual(readSavedCallDevices(), {});

    const first = writeSavedCallDevices({ inputDeviceId: "mic-1", cameraDeviceId: "cam-2" });
    assert.deepEqual(first, { inputDeviceId: "mic-1", cameraDeviceId: "cam-2" });
    assert.deepEqual(readSavedCallDevices(), first);

    const second = writeSavedCallDevices({ outputDeviceId: "spk-3", inputDeviceId: "" });
    assert.deepEqual(second, { cameraDeviceId: "cam-2", outputDeviceId: "spk-3" });
    assert.deepEqual(readSavedCallDevices(), second);
    assert.equal(seen.length, 2);
  } finally {
    unsubscribe();
    storage.restore();
  }
});

test("listAvailableCallDevices enumerates passively without opening media streams", async () => {
  const prevDescriptor = Object.getOwnPropertyDescriptor(globalThis, "navigator");
  let getUserMediaCalls = 0;
  Object.defineProperty(globalThis, "navigator", {
    configurable: true,
    value: {
      mediaDevices: {
        async getUserMedia() {
          getUserMediaCalls += 1;
          throw new Error("getUserMedia must not be called by Settings device enumeration");
        },
        async enumerateDevices() {
          return [
            { kind: "audioinput", deviceId: "default", label: "MacBook Pro Mic" },
            { kind: "audioinput", deviceId: "usb-mic", label: "USB Mic" },
            { kind: "audioinput", deviceId: "", label: "" },
            { kind: "audiooutput", deviceId: "spk-1", label: "Studio Display Speakers" },
            { kind: "videoinput", deviceId: "cam-1", label: "FaceTime HD Camera" },
          ];
        },
      },
    },
  });
  try {
    const devices = await listAvailableCallDevices();
    assert.equal(getUserMediaCalls, 0);
    assert.equal(devices.permissionState, "granted");
    assert.equal(devices.audioInputs.length, 2);
    assert.equal(devices.audioInputs[0].label, "MacBook Pro Mic");
    assert.equal(devices.audioInputs[0].isDefault, true);
    assert.equal(devices.audioOutputs.length, 1);
    assert.equal(devices.videoInputs.length, 1);
  } finally {
    if (prevDescriptor) Object.defineProperty(globalThis, "navigator", prevDescriptor);
    else delete globalThis.navigator;
  }
});

test("CallController stays live-synced with external call preference writes and unsubscribes on close", async () => {
  const storage = installMemoryStorage();
  const controller = makeFakeController();
  try {
    assert.equal(controller.snapshot().skipVideoPreview, false);
    assert.deepEqual(controller.snapshot().selectedDevices, {});

    writeSkipVideoPreview(true);
    writeSavedCallDevices({ inputDeviceId: "mic-9", cameraDeviceId: "cam-4" });
    assert.equal(controller.snapshot().skipVideoPreview, true);
    assert.deepEqual(controller.snapshot().selectedDevices, { inputDeviceId: "mic-9", cameraDeviceId: "cam-4" });

    // Clearing a device with an empty string keeps controller state identical to cleaned storage.
    await controller.selectDevices({ inputDeviceId: "" });
    assert.deepEqual(controller.snapshot().selectedDevices, { cameraDeviceId: "cam-4" });
    assert.deepEqual(readSavedCallDevices(), { cameraDeviceId: "cam-4" });

    controller.close();
    writeSkipVideoPreview(false);
    assert.equal(controller.snapshot().skipVideoPreview, true, "closed controller must unsubscribe from preferences");
  } finally {
    controller.close();
    storage.restore();
  }
});
