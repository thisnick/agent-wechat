import type { NativeContact, NativeContactLabel } from "@agent-wechat/shared";
import { AlertCircle, AtSign, Check, ChevronDown, EyeOff, Globe, Lock, Search, Tag, Users, X } from "lucide-react";
import { useEffect, useRef, useState } from "react";
import { HubAvatar } from "../avatars.tsx";
import type { Connection } from "../connection.ts";
import { emojiText } from "../emoji-text.ts";
import { matchesContactQuery } from "../group-creation.ts";
import { t } from "../i18n.ts";
import { InfoPopover } from "../info-popover.tsx";
import { CloseButton } from "../ui.tsx";
import { MAX_MOMENT_MENTIONS, type MomentVisibilityKind } from "./moment-composer-state.ts";
import type { MomentPostReceipt } from "./moment-post-store.ts";
import "./moment-composer-pickers.css";

function usePickerEscape(open: boolean, onClose: () => void) {
  useEffect(() => {
    if (!open) return;
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.key === "Escape") {
        event.preventDefault();
        event.stopPropagation();
        onClose();
      }
    };
    document.addEventListener("keydown", onKeyDown, true);
    return () => {
      document.removeEventListener("keydown", onKeyDown, true);
    };
  }, [open, onClose]);
}

function contactLabel(contact: NativeContact): string {
  return contact.displayName?.trim() || contact.nickname?.trim() || contact.username || contact.id;
}

/** Visibility pill trigger (`everyone`, `only_me`, `visible_to`, `hidden_from`, or unset `null`). */
export function MomentVisibilityTrigger({
  kind,
  users,
  labelIds,
  open,
  disabled,
  placeholderLabel,
  onToggle,
}: {
  kind: MomentVisibilityKind | null;
  users: readonly string[];
  labelIds: readonly number[];
  open: boolean;
  disabled?: boolean;
  placeholderLabel?: string;
  onToggle: () => void;
}) {
  const audienceCount = users.length + labelIds.length;
  const triggerLabel =
    kind === null
      ? (placeholderLabel ?? t("moments.visibilityLabel"))
      : kind === "everyone"
        ? t("moments.visibilityEveryone")
        : kind === "only_me"
          ? t("moments.visibilityOnlyMe")
          : kind === "visible_to"
            ? audienceCount > 0
              ? t("moments.visibilityVisibleToCount", { count: audienceCount })
              : t("moments.visibilityVisibleTo")
            : audienceCount > 0
              ? t("moments.visibilityHiddenFromCount", { count: audienceCount })
              : t("moments.visibilityHiddenFrom");

  const TriggerIcon = kind === "everyone" ? Globe : kind === "only_me" ? Lock : kind === "hidden_from" ? EyeOff : Users;
  const needsAudience = kind === null || ((kind === "visible_to" || kind === "hidden_from") && audienceCount === 0);

  return (
    <div className="moments-picker-wrap">
      <button
        type="button"
        className={`moments-option-pill${kind !== null && kind !== "everyone" ? " is-active" : ""}${needsAudience ? " is-warning" : ""}${open ? " is-open" : ""}`}
        aria-expanded={open}
        aria-label={`${t("moments.visibilityLabel")}: ${triggerLabel}`}
        disabled={disabled}
        onClick={onToggle}
      >
        <TriggerIcon size={14} strokeWidth={1.8} aria-hidden="true" />
        <span>{triggerLabel}</span>
        <ChevronDown size={13} strokeWidth={1.8} aria-hidden="true" />
      </button>
    </div>
  );
}

/** Inline collapsible visibility & audience selector rendered in normal flow so it never clips or overflows. */
export function MomentVisibilityPanel({
  connection,
  accountId,
  kind,
  users,
  labelIds,
  labels,
  friends,
  onChangeKind,
  onToggleUser,
  onToggleLabel,
  onClose,
}: {
  connection: Connection;
  accountId: string;
  kind: MomentVisibilityKind | null;
  users: readonly string[];
  labelIds: readonly number[];
  labels: readonly NativeContactLabel[];
  friends: readonly NativeContact[];
  onChangeKind: (next: MomentVisibilityKind) => void;
  onToggleUser: (userId: string) => void;
  onToggleLabel: (labelId: number) => void;
  onClose: () => void;
}) {
  const [query, setQuery] = useState("");
  const panelRef = useRef<HTMLElement>(null);
  usePickerEscape(true, onClose);

  useEffect(() => {
    panelRef.current?.scrollIntoView({ block: "nearest" });
  }, []);

  const audienceCount = users.length + labelIds.length;
  const filteredFriends = friends.filter((friend) => matchesContactQuery(friend, query));
  const needsAudience = (kind === "visible_to" || kind === "hidden_from") && audienceCount === 0;

  return (
    <section ref={panelRef} className="moments-picker-panel" aria-label={t("moments.visibilityLabel")}>
      <fieldset className="moments-vis-options" aria-label={t("moments.visibilityLabel")}>
        {(
          [
            { value: "everyone", label: t("moments.visibilityEveryone"), icon: Globe },
            { value: "only_me", label: t("moments.visibilityOnlyMe"), icon: Lock },
            { value: "visible_to", label: t("moments.visibilityVisibleTo"), icon: Users },
            { value: "hidden_from", label: t("moments.visibilityHiddenFrom"), icon: EyeOff },
          ] as const
        ).map((option) => {
          const IconComp = option.icon;
          const selected = kind === option.value;
          return (
            <button
              key={option.value}
              type="button"
              aria-pressed={selected}
              className={`moments-vis-option${selected ? " is-selected" : ""}`}
              onClick={() => {
                onChangeKind(option.value);
                if (option.value === "everyone" || option.value === "only_me") {
                  onClose();
                }
              }}
            >
              <IconComp size={14} strokeWidth={1.8} aria-hidden="true" />
              <span>{option.label}</span>
              {selected && <Check size={14} strokeWidth={2.2} className="moments-vis-check" aria-hidden="true" />}
            </button>
          );
        })}
      </fieldset>

      {(kind === "visible_to" || kind === "hidden_from") && (
        <div className="moments-audience-section">
          <div className="moments-audience-group">
            <span className="moments-audience-heading">{t("moments.visibilityContactLabels")}</span>
            {labels.length === 0 ? (
              <p className="moments-audience-empty">{t("moments.visibilityNoLabels")}</p>
            ) : (
              <div className="moments-label-chips">
                {labels.map((label) => {
                  const checked = labelIds.includes(label.id);
                  const count = friends.filter((friend) => friend.labels.some((ref) => ref.id === label.id)).length;
                  return (
                    <button
                      key={label.id}
                      type="button"
                      className={`moments-label-chip${checked ? " is-selected" : ""}`}
                      aria-pressed={checked}
                      onClick={() => onToggleLabel(label.id)}
                    >
                      <Tag size={11} strokeWidth={1.8} aria-hidden="true" />
                      <span>{emojiText(label.name)}</span>
                      {count > 0 && <span className="moments-label-count">{count}</span>}
                    </button>
                  );
                })}
              </div>
            )}
          </div>

          <div className="moments-audience-group">
            <span className="moments-audience-heading">{t("moments.visibilityFriends")}</span>
            <label className="moments-picker-search">
              <Search size={13} strokeWidth={1.8} aria-hidden="true" />
              <input
                type="search"
                value={query}
                placeholder={t("moments.visibilitySearchFriends")}
                aria-label={t("moments.visibilitySearchFriends")}
                onChange={(event) => setQuery(event.target.value)}
              />
            </label>
            <div className="moments-friend-list">
              {filteredFriends.length === 0 ? (
                <p className="moments-audience-empty">{t("moments.visibilityNoFriends")}</p>
              ) : (
                filteredFriends.map((friend) => {
                  const checked = users.includes(friend.id);
                  const display = contactLabel(friend);
                  return (
                    <button
                      key={friend.id}
                      type="button"
                      className={`moments-friend-row${checked ? " is-selected" : ""}`}
                      aria-pressed={checked}
                      onClick={() => onToggleUser(friend.id)}
                    >
                      <span className="moments-friend-avatar" aria-hidden="true">
                        <HubAvatar connection={connection} account={accountId} username={friend.id} name={display} />
                      </span>
                      <span className="moments-friend-name">{emojiText(display)}</span>
                      <span className={`moments-friend-check${checked ? " is-checked" : ""}`} aria-hidden="true">
                        {checked && <Check size={12} strokeWidth={2.4} />}
                      </span>
                    </button>
                  );
                })
              )}
            </div>
          </div>

          <div className="moments-picker-footer">
            {needsAudience && <span className="moments-picker-hint">{t("moments.visibilityAudienceRequired")}</span>}
            <button type="button" className="moments-btn-secondary moments-picker-done" onClick={onClose}>
              {t("moments.done")}
            </button>
          </div>
        </div>
      )}
    </section>
  );
}

/** `@ Mention` pill trigger, disabled with InfoPopover under `only_me`. */
export function MomentMentionsTrigger({
  mentions,
  disabledByVisibility,
  open,
  disabled,
  onToggle,
}: {
  mentions: readonly string[];
  disabledByVisibility: boolean;
  open: boolean;
  disabled?: boolean;
  onToggle: () => void;
}) {
  const label =
    mentions.length > 0 && !disabledByVisibility
      ? t("moments.mentionsCount", { count: mentions.length, max: MAX_MOMENT_MENTIONS })
      : t("moments.mentionsLabel");

  return (
    <div className="moments-picker-wrap moments-mentions-wrap">
      <button
        type="button"
        className={`moments-option-pill${mentions.length > 0 && !disabledByVisibility ? " is-active" : ""}${open ? " is-open" : ""}`}
        aria-expanded={open}
        disabled={disabled || disabledByVisibility}
        onClick={onToggle}
      >
        <AtSign size={14} strokeWidth={1.8} aria-hidden="true" />
        <span>{label}</span>
      </button>

      {disabledByVisibility && (
        <InfoPopover label={t("moments.mentionsDisabledInfoLabel")} description={t("moments.mentionsDisabledInfoBody")} side="top" align="start" />
      )}
    </div>
  );
}

/** Inline collapsible searchable `@ Mention` friend multi-select capped at 10 friends. */
export function MomentMentionsPanel({
  connection,
  accountId,
  mentions,
  friends,
  onToggleMention,
  onClose,
}: {
  connection: Connection;
  accountId: string;
  mentions: readonly string[];
  friends: readonly NativeContact[];
  onToggleMention: (userId: string) => void;
  onClose: () => void;
}) {
  const [query, setQuery] = useState("");
  const panelRef = useRef<HTMLElement>(null);
  usePickerEscape(true, onClose);

  useEffect(() => {
    panelRef.current?.scrollIntoView({ block: "nearest" });
  }, []);

  const filteredFriends = friends.filter((friend) => matchesContactQuery(friend, query));
  const atLimit = mentions.length >= MAX_MOMENT_MENTIONS;

  return (
    <section ref={panelRef} className="moments-picker-panel" aria-label={t("moments.mentionsLabel")}>
      <div className="moments-mentions-head">
        <span>{t("moments.mentionsLimitHint", { max: MAX_MOMENT_MENTIONS })}</span>
        <span className="moments-mentions-counter">
          {mentions.length}/{MAX_MOMENT_MENTIONS}
        </span>
      </div>
      <label className="moments-picker-search">
        <Search size={13} strokeWidth={1.8} aria-hidden="true" />
        <input
          type="search"
          value={query}
          placeholder={t("moments.visibilitySearchFriends")}
          aria-label={t("moments.visibilitySearchFriends")}
          onChange={(event) => setQuery(event.target.value)}
        />
      </label>
      <div className="moments-friend-list">
        {filteredFriends.length === 0 ? (
          <p className="moments-audience-empty">{t("moments.visibilityNoFriends")}</p>
        ) : (
          filteredFriends.map((friend) => {
            const checked = mentions.includes(friend.id);
            const display = contactLabel(friend);
            const rowDisabled = !checked && atLimit;
            return (
              <button
                key={friend.id}
                type="button"
                className={`moments-friend-row${checked ? " is-selected" : ""}`}
                aria-pressed={checked}
                disabled={rowDisabled}
                onClick={() => onToggleMention(friend.id)}
              >
                <span className="moments-friend-avatar" aria-hidden="true">
                  <HubAvatar connection={connection} account={accountId} username={friend.id} name={display} />
                </span>
                <span className="moments-friend-name">{emojiText(display)}</span>
                <span className={`moments-friend-check${checked ? " is-checked" : ""}`} aria-hidden="true">
                  {checked && <Check size={12} strokeWidth={2.4} />}
                </span>
              </button>
            );
          })
        )}
      </div>
      <div className="moments-picker-footer">
        {atLimit && <span className="moments-picker-hint">{t("moments.mentionsMaxReached", { max: MAX_MOMENT_MENTIONS })}</span>}
        <button type="button" className="moments-btn-secondary moments-picker-done" onClick={onClose}>
          {t("moments.done")}
        </button>
      </div>
    </section>
  );
}

/** Selected mention pills shown below the composer options row. */
export function MomentMentionChips({
  mentions,
  friends,
  disabled,
  onRemove,
}: {
  mentions: readonly string[];
  friends: readonly NativeContact[];
  disabled?: boolean;
  onRemove: (userId: string) => void;
}) {
  if (mentions.length === 0) return null;
  const byId = new Map(friends.map((friend) => [friend.id, contactLabel(friend)]));
  return (
    <div className="moments-mention-chips">
      {mentions.map((userId) => {
        const display = byId.get(userId) ?? userId;
        return (
          <span key={userId} className="moments-mention-chip">
            <span>@{emojiText(display)}</span>
            <button type="button" aria-label={t("moments.mentionsRemove", { name: display })} disabled={disabled} onClick={() => onRemove(userId)}>
              <X size={11} strokeWidth={2} aria-hidden="true" />
            </button>
          </span>
        );
      })}
    </div>
  );
}

/** Calm persistent recovery banner for an unconfirmed (`needs_review` / `uncertain`) `moment_post` receipt. */
export function MomentPostRecoveryBanner({
  receipt,
  busy,
  canOpenAlbum,
  onOpenAlbum,
  onCheckStatus,
  onDismiss,
}: {
  receipt: MomentPostReceipt;
  busy: boolean;
  canOpenAlbum: boolean;
  onOpenAlbum: () => void;
  onCheckStatus: () => void;
  onDismiss: () => void;
}) {
  return (
    <div className="moments-recovery-banner moments-post-recovery" role="status">
      <AlertCircle size={16} strokeWidth={1.8} aria-hidden="true" />
      <div className="moments-recovery-copy">
        <strong>{t("moments.postNeedsReviewTitle")}</strong>
        <span>{receipt.error || t("moments.postNeedsReviewDetail")}</span>
      </div>
      <div className="moments-recovery-actions">
        {canOpenAlbum && (
          <button type="button" className="moments-btn-secondary" disabled={busy} onClick={onOpenAlbum}>
            {t("moments.openAlbum")}
          </button>
        )}
        <button type="button" className="moments-btn-primary" disabled={busy} onClick={onCheckStatus}>
          {busy ? t("moments.checkingStatus") : t("moments.checkStatus")}
        </button>
        <CloseButton size="sm" className="moments-inline-error-close" label={t("moments.dismiss")} title={false} disabled={busy} onClick={onDismiss} />
      </div>
    </div>
  );
}
