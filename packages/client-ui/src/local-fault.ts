import { NativeApiError, type LocalFault } from "@agent-wechat/shared";
import { t } from "./i18n.ts";

const messages: Record<LocalFault, () => string> = {
  too_many_open_files: () => t("main.tooManyOpenFiles"),
  local_storage_failed: () => t("main.localStorageFailed"),
};

/**
 * What the sign-in screen says when a problem on the hub's own computer ended
 * the sign-in: `cause` is a failed sign-in's code, or the error the hub
 * answered instead of starting one. `undefined` for anything else.
 */
export function localFaultMessage(cause: unknown): string | undefined {
  const code = cause instanceof NativeApiError ? cause.code : cause;
  return typeof code === "string" && Object.hasOwn(messages, code) ? messages[code as LocalFault]() : undefined;
}
