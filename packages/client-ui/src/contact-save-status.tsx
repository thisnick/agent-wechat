import { t } from "./i18n.ts";
import { Spinner } from "./primitives/spinner.tsx";
import { Icon } from "./ui.tsx";
import type { SaveState } from "./contact-editor.ts";

/** A contact field's autosave state, shown inline beside its heading. */
export function SaveStatus({
  state,
  retry,
  check,
  retryOriginal,
  busy,
}: {
  state: SaveState | null;
  retry?: () => void;
  check: () => void;
  retryOriginal?: () => void;
  busy: boolean;
}) {
  return (
    <span className={`contact-save-status${state ? ` contact-save-${state}` : ""}`} role="status">
      {state && (
        <>
          {state === "saving" || state === "syncing" ? (
            <Spinner size="xs" />
          ) : (
            <Icon name={state === "saved" ? "check" : state === "unsynced" ? "info" : "alert"} />
          )}
          {t(
            (
              {
                saving: "contactsUi.saving",
                syncing: "contactsUi.syncing",
                unsynced: "contactsUi.notSynced",
                saved: "contactsUi.savedField",
                failed: "contactsUi.notSaved",
                uncertain: "contactsUi.notConfirmed",
              } as const
            )[state],
          )}
          {state === "failed" && retry && (
            <button type="button" onClick={retry}>
              {t("contactsUi.retry")}
            </button>
          )}
          {state === "uncertain" && (
            <button type="button" disabled={busy} onClick={check}>
              {t("contactsUi.check")}
            </button>
          )}
          {state === "uncertain" && retryOriginal && (
            <button type="button" disabled={busy} onClick={retryOriginal}>
              {t("contactsUi.retry")}
            </button>
          )}
        </>
      )}
    </span>
  );
}
