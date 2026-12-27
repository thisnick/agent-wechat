import { NativeApiError, type LocalFault } from "@agent-wechat/shared";
import { t } from "./i18n.ts";

/** Quitting this app stops the hub it runs; any other hub is restarted where it runs. */
const messages: Record<LocalFault, { appHub: () => string; otherHub: () => string }> = {
  too_many_open_files: {
    appHub: () => t("main.tooManyOpenFiles"),
    otherHub: () => t("main.hubTooManyOpenFiles"),
  },
  local_storage_failed: {
    appHub: () => t("main.localStorageFailed"),
    otherHub: () => t("main.hubStorageFailed"),
  },
};

/**
 * What the sign-in screen says when a problem on the hub's own computer ended
 * the sign-in: `cause` is a failed sign-in's code, or the error the hub
 * answered instead of starting one. `undefined` for anything else.
 * `appHub` is whether this desktop app runs the hub.
 */
export function localFaultMessage(cause: unknown, appHub: boolean): string | undefined {
  const code = cause instanceof NativeApiError ? cause.code : cause;
  if (typeof code !== "string" || !Object.hasOwn(messages, code)) return undefined;
  return messages[code as LocalFault][appHub ? "appHub" : "otherHub"]();
}
