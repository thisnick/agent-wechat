import { t } from "../i18n.ts";
import { formatCallDuration, type CallView } from "./call-controller.ts";

/** The text for a call error code. */
export function callErrorText(code: string): string {
  switch (code) {
    case "busy":
      return t("calls.errorBusy");
    case "already_claimed":
      return t("calls.errorAlreadyClaimed");
    case "offer_expired":
      return t("calls.errorOfferExpired");
    case "unsupported":
      return t("calls.errorUnsupported");
    case "microphone_unavailable":
      return t("calls.errorMicrophoneUnavailable");
    case "camera_unavailable":
      return t("calls.errorCameraUnavailable");
    case "output_device_failed":
      return t("calls.errorOutputDeviceFailed");
    case "outcome_unknown":
      return t("calls.noticeUncertain");
    default:
      return t("calls.errorGeneric", { code });
  }
}

/** The status line of a call: its state, or the elapsed time once connected. */
export function callStateLabel(call: CallView, elapsedSeconds: number): string {
  switch (call.state) {
    case "dialing":
      return t("calls.stateDialing");
    case "ringing":
      return t("calls.stateRinging");
    case "connecting":
      return t("calls.stateConnecting");
    case "connected":
      return formatCallDuration(elapsedSeconds);
    case "ending":
      return t("calls.stateEnding");
    case "uncertain":
      return t("calls.stateUncertain");
    default:
      return t("calls.stateEnded");
  }
}
