import type { NativeContact, NativeContactLabel, OwnTextStatus, SetOwnTextStatusInput, TextStatusIconCatalog } from "@agent-wechat/shared";
import { AlertCircle, EyeOff, Globe, Lock, Trash2, Users } from "lucide-react";
import { useCallback, useEffect, useId, useMemo, useRef, useState } from "react";
import type { Connection } from "../connection.ts";
import { isSavedGroupContact } from "../group-creation.ts";
import { t } from "../i18n.ts";
import { MomentVisibilityPanel, MomentVisibilityTrigger } from "../moments/moment-composer-pickers.tsx";
import type { MomentVisibilityKind } from "../moments/moment-composer-state.ts";
import { Dialog } from "../primitives/dialog.tsx";
import { ModalHeader } from "../primitives/modal-header.tsx";
import { Spinner } from "../primitives/spinner.tsx";
import {
  buildStatusVisibility,
  CUSTOM_STATUS_ICON_ID,
  describeStatusVisibility,
  freshStatusKey,
  halfWidthUnits,
  MAX_STATUS_CUSTOM_LABEL_UNITS,
  MAX_STATUS_TEXT_UNITS,
  readableProfileError,
} from "./profile-helpers.ts";
import { StatusIconGlyph } from "./status-icon-glyph.tsx";
import { isUncertainStatusPublishError, type OwnStatusRefreshResult } from "./use-own-status.ts";
import "./own-status-dialog.css";

/**
 * Dialog for setting, updating, or clearing the account's 24-hour personal status.
 * Shows the exact audience who will be able to see the status before posting.
 */
export function OwnStatusDialog({
  connection,
  accountId,
  ownUsername,
  currentStatus,
  contacts,
  labels,
  onSave,
  onClear,
  onRefresh,
  onClose,
}: {
  connection: Connection;
  accountId: string;
  ownUsername: string;
  currentStatus: OwnTextStatus | null;
  contacts: readonly NativeContact[];
  labels: readonly NativeContactLabel[];
  onSave: (input: SetOwnTextStatusInput, idempotencyKey: string) => Promise<OwnTextStatus>;
  onClear: () => Promise<void>;
  onRefresh?: () => Promise<OwnStatusRefreshResult>;
  onClose: () => void;
}) {
  const titleId = useId();
  const closeRef = useRef<HTMLButtonElement>(null);
  const [catalog, setCatalog] = useState<TextStatusIconCatalog | null>(null);
  const [loadingIcons, setLoadingIcons] = useState(true);
  const [iconId, setIconId] = useState(currentStatus?.iconId ?? "");
  const [customLabel, setCustomLabel] = useState(currentStatus?.iconId === CUSTOM_STATUS_ICON_ID ? currentStatus.iconLabel : "");
  const [text, setText] = useState(currentStatus?.text ?? "");
  const [visibilityKind, setVisibilityKind] = useState<MomentVisibilityKind | null>(currentStatus?.visibility.kind ?? null);
  const [visibilityUsers, setVisibilityUsers] = useState<string[]>(() =>
    currentStatus && (currentStatus.visibility.kind === "visible_to" || currentStatus.visibility.kind === "hidden_from")
      ? [...currentStatus.visibility.users]
      : [],
  );
  const [visibilityLabels, setVisibilityLabels] = useState<number[]>(() =>
    currentStatus && (currentStatus.visibility.kind === "visible_to" || currentStatus.visibility.kind === "hidden_from")
      ? [...currentStatus.visibility.labelIds]
      : [],
  );
  const [pickerOpen, setPickerOpen] = useState(false);
  const [submitting, setSubmitting] = useState(false);
  const [clearing, setClearing] = useState(false);
  const [refreshingStatus, setRefreshingStatus] = useState(false);
  const [publishUncertain, setPublishUncertain] = useState(false);
  const [liveNotice, setLiveNotice] = useState("");
  const [error, setError] = useState("");
  const keyRef = useRef<string>(freshStatusKey());
  const iconsAbortRef = useRef<AbortController | null>(null);

  const selectableFriends = useMemo(() => contacts.filter((contact) => isSavedGroupContact(contact, ownUsername)), [contacts, ownUsername]);

  const loadIcons = useCallback(() => {
    iconsAbortRef.current?.abort();
    const controller = new AbortController();
    iconsAbortRef.current = controller;
    setLoadingIcons(true);
    setError("");
    void connection.session.client
      .textStatusIcons(accountId, controller.signal)
      .then((next) => {
        if (controller.signal.aborted) return;
        setCatalog(next);
        setIconId((prev) => {
          const allIcons = next.groups.flatMap((group) => group.icons);
          if (prev && allIcons.some((icon) => icon.id === prev)) return prev;
          return "";
        });
      })
      .catch((cause) => {
        if (controller.signal.aborted) return;
        setError(readableProfileError(cause));
      })
      .finally(() => {
        if (!controller.signal.aborted) setLoadingIcons(false);
      });
  }, [accountId, connection.session.client]);

  useEffect(() => {
    loadIcons();
    return () => iconsAbortRef.current?.abort();
  }, [loadIcons]);

  function markDraftChanged() {
    keyRef.current = freshStatusKey();
    setError("");
    setLiveNotice("");
    setPublishUncertain(false);
  }

  const textUnits = halfWidthUnits(text);
  const textOver = textUnits > MAX_STATUS_TEXT_UNITS;
  const isCustomIcon = iconId === CUSTOM_STATUS_ICON_ID;
  const customTrimmed = customLabel.trim();
  const customUnits = halfWidthUnits(customTrimmed);
  const customInvalid = isCustomIcon && (!customTrimmed || customUnits > MAX_STATUS_CUSTOM_LABEL_UNITS);
  const visibility = visibilityKind ? buildStatusVisibility(visibilityKind, visibilityUsers, visibilityLabels) : null;
  const needsAudience =
    visibilityKind === null ||
    ((visibilityKind === "visible_to" || visibilityKind === "hidden_from") && visibilityUsers.length === 0 && visibilityLabels.length === 0);
  const busy = submitting || clearing || refreshingStatus;
  const canPost = !busy && !loadingIcons && Boolean(iconId) && !textOver && !customInvalid && !needsAudience && visibility !== null;
  const audienceSummary = visibility ? describeStatusVisibility(visibility, selectableFriends, labels) : "";
  const AudienceIcon = visibilityKind === "everyone" ? Globe : visibilityKind === "only_me" ? Lock : visibilityKind === "hidden_from" ? EyeOff : Users;

  async function submit() {
    if (!canPost || !visibility) return;
    setPickerOpen(false);
    setSubmitting(true);
    setError("");
    setLiveNotice("");
    setPublishUncertain(false);
    const payload: SetOwnTextStatusInput = {
      iconId,
      ...(isCustomIcon ? { iconLabel: customTrimmed } : {}),
      text,
      visibility,
    };
    try {
      await onSave(payload, keyRef.current);
      onClose();
    } catch (cause) {
      setError(readableProfileError(cause));
      setPublishUncertain(isUncertainStatusPublishError(cause));
    } finally {
      setSubmitting(false);
    }
  }

  async function refreshStatus() {
    if (!onRefresh || busy) return;
    setRefreshingStatus(true);
    try {
      const result = await onRefresh();
      if (result.ok) {
        keyRef.current = freshStatusKey();
        setError("");
        setPublishUncertain(false);
        setLiveNotice(
          result.status
            ? t("me.statusRefreshedActive", {
                icon: result.status.iconLabel || result.status.iconId,
                audience: describeStatusVisibility(result.status.visibility, selectableFriends, labels),
              })
            : t("me.statusRefreshedNone"),
        );
      } else if (result.error) {
        setLiveNotice("");
        setError(result.error);
      }
    } finally {
      setRefreshingStatus(false);
    }
  }

  async function clearActive() {
    setPickerOpen(false);
    setClearing(true);
    setError("");
    setLiveNotice("");
    setPublishUncertain(false);
    try {
      await onClear();
      onClose();
    } catch (cause) {
      setError(readableProfileError(cause));
    } finally {
      setClearing(false);
    }
  }

  return (
    <Dialog className="own-status-dialog" size="lg" labelledBy={titleId} busy={busy} closeDisabled={busy} initialFocusRef={closeRef} onClose={onClose}>
      <ModalHeader
        title={t("me.statusDialogTitle")}
        titleId={titleId}
        onClose={onClose}
        closeLabel={t("me.closeDialog")}
        closeButtonRef={closeRef}
        closeDisabled={busy}
      />

      <div className="own-status-body">
        <div className="own-status-section">
          <span className="own-status-label">{t("me.statusIconHeading")}</span>
          {loadingIcons ? (
            <div className="own-status-loading" role="status" aria-live="polite">
              <Spinner size="sm" tone="accent" />
              <span>{t("me.statusLoadingIcons")}</span>
            </div>
          ) : catalog && catalog.groups.length > 0 ? (
            <div className="own-status-groups">
              {catalog.groups.map((group) => (
                <div key={group.id} className="own-status-group">
                  <span className="own-status-group-name">{group.name}</span>
                  <div className="own-status-icon-grid">
                    {group.icons.map((icon) => {
                      const selected = icon.id === iconId;
                      return (
                        <button
                          key={icon.id}
                          type="button"
                          className={`own-status-icon-chip${selected ? " is-selected" : ""}`}
                          aria-pressed={selected}
                          disabled={busy}
                          onClick={() => {
                            setIconId(icon.id);
                            markDraftChanged();
                          }}
                        >
                          <StatusIconGlyph iconId={icon.id} size={14} />
                          <span>{icon.label}</span>
                        </button>
                      );
                    })}
                  </div>
                </div>
              ))}
            </div>
          ) : null}
        </div>

        {isCustomIcon && (
          <div className="own-status-section">
            <label className="own-status-label" htmlFor="own-status-custom-label">
              {t("me.statusCustomLabel")}
            </label>
            <input
              id="own-status-custom-label"
              type="text"
              className="me-input"
              placeholder={t("me.statusCustomLabelPlaceholder")}
              value={customLabel}
              disabled={busy}
              onChange={(event) => {
                setCustomLabel(event.target.value);
                markDraftChanged();
              }}
            />
            <div className="me-editor-meta">
              <span className={`me-counter${customUnits > MAX_STATUS_CUSTOM_LABEL_UNITS ? " is-over" : ""}`}>
                {t("me.statusTextCounter", { count: customUnits, max: MAX_STATUS_CUSTOM_LABEL_UNITS })}
              </span>
            </div>
          </div>
        )}

        <div className="own-status-section">
          <label className="own-status-label" htmlFor="own-status-text">
            {t("me.statusTextLabel")}
          </label>
          <textarea
            id="own-status-text"
            className="me-textarea own-status-textarea"
            placeholder={t("me.statusTextPlaceholder")}
            value={text}
            disabled={busy}
            onChange={(event) => {
              setText(event.target.value);
              markDraftChanged();
            }}
          />
          <div className="me-editor-meta">
            <span>{t("me.statusActive24h")}</span>
            <span className={`me-counter${textOver ? " is-over" : ""}`}>{t("me.statusTextCounter", { count: textUnits, max: MAX_STATUS_TEXT_UNITS })}</span>
          </div>
        </div>

        <div className="own-status-section">
          <div className="own-status-visibility-row">
            <span className="own-status-label">{t("me.statusVisibilityHeading")}</span>
            <MomentVisibilityTrigger
              kind={visibilityKind}
              users={visibilityUsers}
              labelIds={visibilityLabels}
              open={pickerOpen}
              disabled={busy}
              placeholderLabel={t("me.statusAudienceChoose")}
              onToggle={() => setPickerOpen((open) => !open)}
            />
          </div>

          {pickerOpen && !busy && (
            <MomentVisibilityPanel
              connection={connection}
              accountId={accountId}
              kind={visibilityKind}
              users={visibilityUsers}
              labelIds={visibilityLabels}
              labels={labels}
              friends={selectableFriends}
              onChangeKind={(next) => {
                setVisibilityKind(next);
                markDraftChanged();
              }}
              onToggleUser={(userId) => {
                setVisibilityUsers((prev) => (prev.includes(userId) ? prev.filter((id) => id !== userId) : [...prev, userId]));
                markDraftChanged();
              }}
              onToggleLabel={(labelId) => {
                setVisibilityLabels((prev) => (prev.includes(labelId) ? prev.filter((id) => id !== labelId) : [...prev, labelId]));
                markDraftChanged();
              }}
              onClose={() => setPickerOpen(false)}
            />
          )}

          <div className={`own-status-audience-preview${needsAudience ? " is-warning" : ""}`} role="status">
            <AudienceIcon size={15} strokeWidth={1.85} aria-hidden="true" />
            <span>
              {visibilityKind === null
                ? t("me.statusAudienceNeedChoice")
                : needsAudience
                  ? t("me.statusAudienceNeedSelection")
                  : t("me.statusAudienceBanner", { audience: audienceSummary })}
            </span>
          </div>
        </div>

        {liveNotice && (
          <div className="own-status-audience-preview" role="status">
            <span>{liveNotice}</span>
          </div>
        )}

        {error && (
          <div className="own-status-error" role="alert">
            <AlertCircle size={15} strokeWidth={1.85} aria-hidden="true" />
            <span>{error}</span>
            {!catalog && !loadingIcons && (
              <button type="button" className="me-row-link" onClick={loadIcons}>
                {t("me.retry")}
              </button>
            )}
            {publishUncertain && onRefresh && (
              <button type="button" className="me-row-link" disabled={busy} onClick={() => void refreshStatus()}>
                {t("me.statusRefresh")}
              </button>
            )}
          </div>
        )}

        <div className="own-status-footer">
          <div>
            {currentStatus && (
              <button type="button" className="me-status-clear-btn" disabled={busy} onClick={() => void clearActive()}>
                {clearing ? <Spinner size="sm" /> : <Trash2 size={14} strokeWidth={1.85} aria-hidden="true" />}
                <span>{clearing ? t("me.statusClearing") : t("me.statusClear")}</span>
              </button>
            )}
          </div>
          <div className="own-status-footer-right">
            <button type="button" className="me-btn is-secondary" disabled={busy} onClick={onClose}>
              {t("me.cancel")}
            </button>
            <button type="button" className="me-btn is-primary" disabled={!canPost} onClick={() => void submit()}>
              {submitting && <Spinner size="sm" />}
              <span>{submitting ? t("me.statusPosting") : t("me.statusPost")}</span>
            </button>
          </div>
        </div>
      </div>
    </Dialog>
  );
}
