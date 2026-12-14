import { desktop, desktopInvoke } from "../desktop.ts";
import { t } from "../i18n.ts";
import { EMPTY_CALL_DEVICES, type CallDevice, type CallDeviceSelection, type CallDevicesSnapshot } from "./media-backend.ts";

export const SKIP_PREVIEW_STORAGE_KEY = "agentwechat-call-skip-preview";
export const DEVICES_STORAGE_KEY = "agentwechat-call-devices";

type AudioContextWithSink = {
  setSinkId?: (sinkId: string) => Promise<void>;
};

export type CallPreferencesPatch = {
  skipVideoPreview?: boolean;
  selectedDevices?: CallDeviceSelection;
};

const listeners = new Set<(patch: CallPreferencesPatch) => void>();
let storageBound = false;

function notify(patch: CallPreferencesPatch) {
  for (const listener of [...listeners]) listener(patch);
}

function ensureStorageListener() {
  if (storageBound || typeof globalThis.addEventListener !== "function") return;
  storageBound = true;
  globalThis.addEventListener("storage", (event: StorageEvent) => {
    if (event.key === null) {
      notify({ skipVideoPreview: readSkipVideoPreview(), selectedDevices: readSavedCallDevices() });
    } else if (event.key === SKIP_PREVIEW_STORAGE_KEY) {
      notify({ skipVideoPreview: readSkipVideoPreview() });
    } else if (event.key === DEVICES_STORAGE_KEY) {
      notify({ selectedDevices: readSavedCallDevices() });
    }
  });
}

/** Reads whether the pre-call camera preview popover is skipped on video calls. */
export function readSkipVideoPreview(): boolean {
  try {
    return globalThis.localStorage?.getItem(SKIP_PREVIEW_STORAGE_KEY) === "1";
  } catch {
    return false;
  }
}

/** Persists whether the pre-call camera preview popover is skipped and notifies listeners. */
export function writeSkipVideoPreview(skip: boolean): void {
  try {
    if (skip) globalThis.localStorage?.setItem(SKIP_PREVIEW_STORAGE_KEY, "1");
    else globalThis.localStorage?.removeItem(SKIP_PREVIEW_STORAGE_KEY);
  } catch {
    /* Optional browser preference. */
  }
  notify({ skipVideoPreview: skip });
}

/** Reads the saved audio/video device selection from local storage. */
export function readSavedCallDevices(): CallDeviceSelection {
  try {
    const parsed = JSON.parse(globalThis.localStorage?.getItem(DEVICES_STORAGE_KEY) ?? "null");
    if (parsed && typeof parsed === "object") {
      return {
        ...(typeof parsed.inputDeviceId === "string" && parsed.inputDeviceId ? { inputDeviceId: parsed.inputDeviceId } : {}),
        ...(typeof parsed.outputDeviceId === "string" && parsed.outputDeviceId ? { outputDeviceId: parsed.outputDeviceId } : {}),
        ...(typeof parsed.cameraDeviceId === "string" && parsed.cameraDeviceId ? { cameraDeviceId: parsed.cameraDeviceId } : {}),
      };
    }
  } catch {
    /* Fall back to system defaults. */
  }
  return {};
}

/** Merges and persists audio/video device preferences and notifies listeners. */
export function writeSavedCallDevices(patch: CallDeviceSelection): CallDeviceSelection {
  const merged: CallDeviceSelection = { ...readSavedCallDevices(), ...patch };
  const cleaned: CallDeviceSelection = {
    ...(merged.inputDeviceId ? { inputDeviceId: merged.inputDeviceId } : {}),
    ...(merged.outputDeviceId ? { outputDeviceId: merged.outputDeviceId } : {}),
    ...(merged.cameraDeviceId ? { cameraDeviceId: merged.cameraDeviceId } : {}),
  };
  try {
    globalThis.localStorage?.setItem(DEVICES_STORAGE_KEY, JSON.stringify(cleaned));
  } catch {
    /* Optional browser preference. */
  }
  notify({ selectedDevices: cleaned });
  return cleaned;
}

/** Subscribes to in-tab and cross-tab changes to saved call preferences. */
export function subscribeCallPreferences(listener: (patch: CallPreferencesPatch) => void): () => void {
  ensureStorageListener();
  listeners.add(listener);
  return () => {
    listeners.delete(listener);
  };
}

/**
 * Passively enumerates audio/video devices for Settings without opening camera or
 * microphone streams or prompting for media permissions.
 */
export async function listAvailableCallDevices(): Promise<CallDevicesSnapshot> {
  if (desktop) {
    try {
      return await desktopInvoke<CallDevicesSnapshot>("call_devices");
    } catch {
      return {
        ...EMPTY_CALL_DEVICES,
        supportsOutputSelection: true,
      };
    }
  }
  const supportsOutputSelection =
    typeof AudioContext !== "undefined" && typeof (AudioContext.prototype as unknown as AudioContextWithSink).setSinkId === "function";
  if (typeof navigator === "undefined" || !navigator.mediaDevices?.enumerateDevices) {
    return { ...EMPTY_CALL_DEVICES, supportsOutputSelection };
  }
  try {
    const raw = await navigator.mediaDevices.enumerateDevices();
    const mapList = (kind: CallDevice["kind"]): CallDevice[] =>
      raw
        .filter((item) => item.kind === kind && item.deviceId !== "")
        .map((item, idx) => ({
          id: item.deviceId,
          label: item.label || `${kind === "audioinput" ? t("calls.microphone") : kind === "audiooutput" ? t("calls.speaker") : t("calls.camera")} ${idx + 1}`,
          kind,
          isDefault: item.deviceId === "default" || idx === 0,
        }));
    const hasLabels = raw.some((item) => Boolean(item.label));
    return {
      audioInputs: mapList("audioinput"),
      audioOutputs: mapList("audiooutput"),
      videoInputs: mapList("videoinput"),
      permissionState: hasLabels ? "granted" : "unknown",
      supportsOutputSelection,
    };
  } catch {
    return { ...EMPTY_CALL_DEVICES, permissionState: "denied", supportsOutputSelection };
  }
}
