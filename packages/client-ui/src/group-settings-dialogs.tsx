import { useEffect, useId, useRef, useState, useSyncExternalStore } from "react";
import type { NativeContact, NativeGroup, NativeGroupMember } from "@agent-wechat/shared";
import { HubAvatar } from "./avatars.tsx";
import type { Connection } from "./connection.ts";
import { addableGroupContacts, GroupMutations, groupEnded, isThreadPreferenceAction, matchesContactQuery, type GroupAction } from "./group-creation.ts";
import {
  groupSettingOutcomeError,
  MAX_GROUP_ANNOUNCEMENT_CHARS,
  MAX_GROUP_REMARK_BYTES,
  normalizeGroupAnnouncement,
  normalizeGroupRemark,
  validateGroupAnnouncement,
  validateGroupRemark,
  waitGroupSettingOperation,
} from "./group-extras-helpers.ts";
import { formatLocale, richText, t } from "./i18n.ts";
import { InfoPopover } from "./info-popover.tsx";
import { readableError } from "./session.ts";
import { Icon } from "./ui.tsx";
import "./contact-requests.css";
import "./group-settings.css";

function groupLabel(action: GroupAction["action"]): string {
  switch (action) {
    case "create":
      return t("groupSettings.createGroup");
    case "rename":
      return t("groupSettings.renameGroup");
    case "leave":
      return t("groupSettings.leaveGroup");
    case "add_members":
      return t("groupSettings.addMembers");
    case "remove_members":
      return t("groupSettings.removeMembers");
    case "my_name":
      return t("groupSettings.myNameGroup");
    case "set_announcement":
      return t("groupSettings.groupAnnouncement");
    case "clear_announcement":
      return t("groupSettings.clearAnnouncement");
    case "mute":
      return t("groupSettings.notifications");
    case "pin":
      return t("groupSettings.pinChat");
    case "fold":
      return t("threadFold.minimizeGroup");
  }
}

type Result = {
  groupId?: string;
  remoteOutcome?: string;
  memberOutcome?: string;
  profileProjection?: string;
  members?: { username: string; status: number | null }[];
  unconfirmedMembers?: string[];
  steps?: { accepted: boolean }[];
};

export function GroupResult({ model }: { model: GroupMutations }) {
  const state = useSyncExternalStore(model.subscribe, model.snapshot);
  const receipt = state.receipt;
  if (!receipt || isThreadPreferenceAction(receipt.input.action)) return null;
  const operation = receipt.operation;
  const result = operation?.result as Result | undefined;
  const partial = result?.memberOutcome === "partial";
  return (
    <div className="group-operation-result">
      <p role="status">
        {receipt.notAdmitted
          ? t("groupSettings.changeWasnTSubmitted")
          : operation?.state === "succeeded"
            ? partial
              ? receipt.input.action === "create"
                ? t("groupSettings.groupCreatedSomeSelectedContacts")
                : t("groupSettings.groupUpdatedSomeMemberChanges")
              : receipt.input.action === "leave"
                ? t("groupSettings.leftGroupCachedHistoryStill")
                : receipt.input.action === "create"
                  ? t("groupSettings.groupCreated")
                  : receipt.input.action === "set_announcement"
                    ? t("groupSettings.announcementPublished")
                    : t("groupSettings.groupUpdated")
            : operation?.state === "needs_review"
              ? t("groupSettings.outcomeCouldnTConfirmedCheck")
              : operation?.state === "failed"
                ? t("groupSettings.changeFailedReviewResultBefore")
                : operation?.state === "cancelled"
                  ? t("groupSettings.cancelledBeforeSubmission")
                  : operation
                    ? t("groupSettings.updatingGroup")
                    : t("groupSettings.checkingWhetherChangeWasSubmitted")}
      </p>
      {result?.members && result.members.length > 0 && (
        <ul className="group-member-results">
          {result.members.map((member) => (
            <li key={member.username}>
              <span>{member.username}</span>
              <small>
                {receipt.input.action === "remove_members" && member.status === null
                  ? t("groupSettings.removalAcknowledged")
                  : member.status === 0
                    ? t("groupSettings.accepted")
                    : t("groupSettings.notConfirmedStatus", { status: member.status ?? t("groupSettings.statusUnknown") })}
              </small>
            </li>
          ))}
        </ul>
      )}
      {!!result?.unconfirmedMembers?.length && (
        <p className="field-help">{t("groupSettings.unconfirmedTheseMembersWereNot", { name: result.unconfirmedMembers.join(", ") })}</p>
      )}
      {result?.steps?.some((step) => !step.accepted) && (
        <p className="field-help">
          {t("groupSettings.oneMoreStepsWereRejected")}
          {receipt.input.action === "leave" ? t("groupSettings.finalQuitResultShownAbove") : t("groupSettings.refreshGroupInspectCurrentState")}
        </p>
      )}
      {result?.remoteOutcome === "accepted" && result.profileProjection === "pending" && (
        <p className="field-help">{t("groupSettings.wechatAcceptedChangeSavedView")}</p>
      )}
      {partial && <p className="field-help">{t("groupSettings.noMembersWillRetriedAutomatically")}</p>}
      {state.error && (
        <p className="attachment-error" role="alert">
          {state.error}
        </p>
      )}
    </div>
  );
}

function GroupReceiptFooter({ model, close }: { model: GroupMutations; close: () => void }) {
  const operation = useSyncExternalStore(model.subscribe, model.snapshot);
  const receipt = operation.receipt;
  if (!receipt) return null;
  const receiptState = receipt.operation?.state;
  const canDismiss = receipt.notAdmitted || (groupEnded(receipt.operation) && receiptState !== "needs_review");
  return (
    <div className="group-edit-footer">
      {!canDismiss && (
        <button type="button" className="secondary" disabled={operation.busy} onClick={() => void model.check()}>
          {t("groupSettings.checkStatus")}
        </button>
      )}
      {receipt.operation && !groupEnded(receipt.operation) && (
        <button type="button" className="text-button" disabled={operation.busy} onClick={() => void model.cancel()}>
          {t("groupSettings.cancelIfNotStarted")}
        </button>
      )}
      {canDismiss && (
        <button
          type="button"
          className="primary"
          onClick={() => {
            model.clear();
            close();
          }}
        >
          {t("groupSettings.done")}
        </button>
      )}
    </div>
  );
}

/** Modal for setting or clearing this account's private remark for a group (no idempotency key). */
export function GroupRemarkDialog({
  connection,
  account,
  groupId,
  currentRemark,
  onSaved,
  close,
}: {
  connection: Connection;
  account: string;
  groupId: string;
  currentRemark: string;
  onSaved: () => Promise<void>;
  close: () => void;
}) {
  const dialogRef = useRef<HTMLDialogElement>(null);
  const inputRef = useRef<HTMLInputElement>(null);
  const abortRef = useRef<AbortController | null>(null);
  const inputId = useId();
  const [draft, setDraft] = useState(currentRemark);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");

  useEffect(() => {
    const dialog = dialogRef.current;
    if (!dialog) return;
    dialog.showModal();
    inputRef.current?.focus();
    return () => {
      abortRef.current?.abort();
      if (dialog.open) dialog.close();
    };
  }, []);

  const validation = validateGroupRemark(draft);
  const unchanged = validation.normalized === normalizeGroupRemark(currentRemark);

  async function save() {
    if (!validation.valid || unchanged || busy) return;
    abortRef.current?.abort();
    const controller = new AbortController();
    abortRef.current = controller;
    setBusy(true);
    setError("");
    try {
      const started = await connection.session.client.setGroupRemark(account, groupId, validation.normalized, controller.signal);
      const settled = await waitGroupSettingOperation(connection.session.client, account, started, controller.signal);
      if (controller.signal.aborted) return;
      const outcomeError = groupSettingOutcomeError(settled, "remark");
      if (outcomeError) {
        setError(outcomeError);
        return;
      }
      await onSaved();
      if (!controller.signal.aborted) close();
    } catch (cause) {
      if (!controller.signal.aborted) setError(readableError(cause));
    } finally {
      if (!controller.signal.aborted) setBusy(false);
    }
  }

  return (
    <dialog
      ref={dialogRef}
      className="contact-request-dialog group-extras-dialog"
      aria-label={t("groupSettings.groupRemark")}
      onCancel={(event) => {
        event.preventDefault();
        if (!busy) close();
      }}
      onClose={close}
    >
      <div className="contact-request-heading">
        <div className="group-dialog-title-row">
          <h2>{t("groupSettings.groupRemark")}</h2>
          <InfoPopover label={t("groupSettings.remarkInfoLabel")} title={t("groupSettings.remarkInfoTitle")} align="start" side="top">
            {t("groupSettings.remarkInfoBody")}
          </InfoPopover>
        </div>
        <button type="button" className="icon-btn" disabled={busy} aria-label={t("groupSettings.closeGroupSettings")} onClick={close}>
          <Icon name="close" />
        </button>
      </div>
      <form
        onSubmit={(event) => {
          event.preventDefault();
          void save();
        }}
      >
        <div className="group-field-block">
          <label className="sr-only" htmlFor={inputId}>
            {t("groupSettings.groupRemark")}
          </label>
          <input
            ref={inputRef}
            id={inputId}
            className="group-text-input"
            value={draft}
            disabled={busy}
            placeholder={t("groupSettings.remarkPlaceholder")}
            onChange={(event) => setDraft(event.target.value)}
          />
          <div className="group-input-meta">
            <span className="group-input-hint">{validation.normalized === "" ? t("groupSettings.blankClearsRemark") : ""}</span>
            <span className={`group-char-counter${validation.reason === "too_long" ? " is-over-limit" : ""}`}>
              {t("groupSettings.remarkByteCount", { used: validation.bytes, max: MAX_GROUP_REMARK_BYTES })}
            </span>
          </div>
        </div>
        {validation.reason === "too_long" && (
          <p className="attachment-error" role="alert">
            {t("groupSettings.remarkTooLong", { max: MAX_GROUP_REMARK_BYTES })}
          </p>
        )}
        {validation.reason === "control_chars" && (
          <p className="attachment-error" role="alert">
            {t("groupSettings.remarkInvalidCharacters")}
          </p>
        )}
        {error && (
          <p className="attachment-error" role="alert">
            {error}
          </p>
        )}
        <div className="group-edit-footer">
          <button type="button" className="secondary" disabled={busy} onClick={close}>
            {t("groupSettings.cancel")}
          </button>
          <button type="submit" className="primary" disabled={!validation.valid || unchanged || busy}>
            {busy ? t("groupSettings.saving") : t("groupSettings.saveChanges")}
          </button>
        </div>
      </form>
      {connection.simulator && <p className="field-help group-dialog-sim-note">{t("groupSettings.simulatorAccountNoRealWechat")}</p>}
    </dialog>
  );
}

/**
 * Modal for publishing or editing a text-only group announcement through
 * `GroupMutations` with persisted idempotency-key receipt recovery.
 */
export function GroupAnnouncementDialog({
  connection,
  groupId,
  model,
  initialText,
  canPublish,
  close,
}: {
  connection: Connection;
  groupId: string;
  model: GroupMutations;
  initialText: string;
  canPublish: boolean;
  close: () => void;
}) {
  const dialogRef = useRef<HTMLDialogElement>(null);
  const textareaRef = useRef<HTMLTextAreaElement>(null);
  const operation = useSyncExternalStore(model.subscribe, model.snapshot);
  const [draft, setDraft] = useState(initialText);

  useEffect(() => {
    const dialog = dialogRef.current;
    if (!dialog) return;
    dialog.showModal();
    textareaRef.current?.focus();
    return () => {
      if (dialog.open) dialog.close();
    };
  }, []);

  const validation = validateGroupAnnouncement(draft);
  const unchanged = validation.normalized === normalizeGroupAnnouncement(initialText);
  const formatter = new Intl.NumberFormat(formatLocale());
  const showReceipt = !!operation.receipt && !isThreadPreferenceAction(operation.receipt.input.action);

  async function publish() {
    if (!validation.valid || unchanged || !canPublish || operation.busy) return;
    await model.run({ action: "set_announcement", groupId, text: validation.normalized });
  }

  return (
    <dialog
      ref={dialogRef}
      className="contact-request-dialog group-extras-dialog group-announcement-dialog"
      aria-label={t("groupSettings.groupAnnouncement")}
      onCancel={(event) => {
        event.preventDefault();
        close();
      }}
      onClose={close}
    >
      <div className="contact-request-heading">
        <h2>{t("groupSettings.groupAnnouncement")}</h2>
        <button type="button" className="icon-btn" aria-label={t("groupSettings.closeGroupSettings")} onClick={close}>
          <Icon name="close" />
        </button>
      </div>
      {showReceipt ? (
        <>
          <GroupResult model={model} />
          <GroupReceiptFooter model={model} close={close} />
        </>
      ) : (
        <form
          onSubmit={(event) => {
            event.preventDefault();
            void publish();
          }}
        >
          <div className="group-field-block">
            <textarea
              ref={textareaRef}
              className="group-announcement-textarea"
              rows={5}
              value={draft}
              disabled={operation.busy}
              aria-label={t("groupSettings.announcement")}
              placeholder={t("groupSettings.announcementPlaceholder")}
              onChange={(event) => setDraft(event.target.value)}
            />
            <div className="group-input-meta">
              <span className="group-announcement-notify">{t("groupSettings.notifiesAllOnPublish")}</span>
              <span className={`group-char-counter${validation.reason === "too_long" ? " is-over-limit" : ""}`}>
                {t("groupSettings.announcementCharCount", {
                  count: formatter.format(validation.chars),
                  max: formatter.format(MAX_GROUP_ANNOUNCEMENT_CHARS),
                })}
              </span>
            </div>
          </div>
          {validation.reason === "too_long" && (
            <p className="attachment-error" role="alert">
              {t("groupSettings.announcementTooLong", { max: formatter.format(MAX_GROUP_ANNOUNCEMENT_CHARS) })}
            </p>
          )}
          {validation.reason === "control_chars" && (
            <p className="attachment-error" role="alert">
              {t("groupSettings.announcementInvalidCharacters")}
            </p>
          )}
          <div className="group-edit-footer">
            <button type="button" className="secondary" disabled={operation.busy} onClick={close}>
              {t("groupSettings.cancel")}
            </button>
            <button type="submit" className="primary" disabled={!validation.valid || unchanged || !canPublish || operation.busy}>
              {operation.busy ? t("groupSettings.publishing") : t("groupSettings.publish")}
            </button>
          </div>
        </form>
      )}
      {connection.simulator && <p className="field-help group-dialog-sim-note">{t("groupSettings.simulatorAccountNoRealWechat")}</p>}
    </dialog>
  );
}

/** Modal for existing keyed group mutations (rename, my name, members, clear announcement, leave, result). */
export function GroupEditDialog({
  connection,
  account,
  groupId,
  title,
  group,
  members,
  contacts,
  own,
  model,
  mode,
  enabled,
  refreshing,
  close,
}: {
  connection: Connection;
  account: string;
  groupId: string;
  title: string;
  group: NativeGroup | null;
  members: NativeGroupMember[];
  contacts: NativeContact[];
  own?: string | null;
  model: GroupMutations;
  mode: GroupAction["action"] | "result";
  enabled: (action: GroupAction["action"]) => boolean;
  refreshing: boolean;
  close: () => void;
}) {
  const dialogRef = useRef<HTMLDialogElement>(null);
  const inputRef = useRef<HTMLInputElement>(null);
  const operation = useSyncExternalStore(model.subscribe, model.snapshot);
  const sharedName = group?.name === undefined ? (group?.displayName === groupId ? null : group?.displayName) : group.name;
  const [draft, setDraft] = useState(mode === "rename" ? sharedName || "" : mode === "my_name" ? group?.myDisplayName || "" : "");
  const [query, setQuery] = useState("");
  const [selected, setSelected] = useState<string[]>([]);

  useEffect(() => {
    const dialog = dialogRef.current;
    if (!dialog) return;
    dialog.showModal();
    inputRef.current?.focus();
    return () => {
      dialog.close();
    };
  }, []);

  async function submit() {
    if (mode === "result" || mode === "create" || mode === "pin" || mode === "fold" || mode === "set_announcement") return;
    let input: GroupAction;
    if (mode === "rename") input = { action: mode, groupId, name: draft };
    else if (mode === "my_name") input = { action: mode, groupId, displayName: draft };
    else if (mode === "add_members" || mode === "remove_members") input = { action: mode, groupId, members: selected };
    else if (mode === "mute") input = { action: mode, groupId, muted: group?.muted !== true };
    else input = { action: mode, groupId };
    await model.run(input);
  }

  const choices =
    mode === "remove_members"
      ? members
          .filter((member) => member.id !== own)
          .map((member) => ({
            ...member,
            label: member.roomDisplayName || member.displayName || member.id,
          }))
      : addableGroupContacts(contacts, members, own).map((contact) => ({
          ...contact,
          label: contact.displayName || contact.id,
        }));
  const visible = choices.filter((item) => matchesContactQuery(item, query));
  const textMode = mode === "rename" || mode === "my_name";
  const memberMode = mode === "add_members" || mode === "remove_members";
  const blocked = mode === "result" || !enabled(mode) || refreshing;
  const showReceipt = !!operation.receipt && !isThreadPreferenceAction(operation.receipt.input.action);

  return (
    <dialog
      ref={dialogRef}
      className="contact-request-dialog modal group-edit"
      aria-label={mode === "result" ? t("groupSettings.groupChangeResult") : groupLabel(mode)}
      onCancel={(event) => {
        event.preventDefault();
        close();
      }}
      onClose={close}
    >
      <div className="modal-head">
        <h2>{mode === "result" ? t("groupSettings.groupChangeResult") : groupLabel(mode)}</h2>
        <button type="button" className="icon-btn" aria-label={t("groupSettings.closeGroupSettings")} onClick={close}>
          <Icon name="close" />
        </button>
      </div>
      {showReceipt ? (
        <>
          <GroupResult model={model} />
          <GroupReceiptFooter model={model} close={close} />
        </>
      ) : (
        <form
          onSubmit={(event) => {
            event.preventDefault();
            void submit();
          }}
        >
          {textMode && (
            <label className="group-name">
              {mode === "rename" ? t("groupSettings.groupName") : t("groupSettings.myDisplayName")}
              <input
                ref={inputRef}
                aria-label={mode === "rename" ? t("groupSettings.groupName") : t("groupSettings.myDisplayName")}
                maxLength={512}
                value={draft}
                onChange={(event) => setDraft(event.target.value)}
              />
              <small className="field-help">
                {mode === "rename" ? t("groupSettings.everyoneGroupCanSeeName") : t("groupSettings.leaveBlankUseProfileName")}
              </small>
            </label>
          )}
          {memberMode && (
            <div className="member-picker">
              <label className="search">
                <input
                  ref={inputRef}
                  aria-label={t("groupSettings.findGroupContacts")}
                  placeholder={t("groupSettings.findContacts")}
                  value={query}
                  onChange={(event) => setQuery(event.target.value)}
                />
              </label>
              <div className="new-chat-contacts">
                {visible.map((item) => (
                  <label className="new-chat-contact" key={item.id}>
                    <HubAvatar connection={connection} account={account} username={item.id} name={item.label} />
                    <span>{item.label}</span>
                    <input
                      type="checkbox"
                      aria-label={t("groupSettings.select", { value: item.label })}
                      checked={selected.includes(item.id)}
                      disabled={!selected.includes(item.id) && selected.length >= 40}
                      onChange={() => setSelected((current) => (current.includes(item.id) ? current.filter((id) => id !== item.id) : [...current, item.id]))}
                    />
                  </label>
                ))}
                {!visible.length && <p className="no-results">{t("groupSettings.noContactsAvailableRefreshGroup")}</p>}
              </div>
              <p className="field-help member-picker-help">{t("groupSettings.selectedWechatChecksWhoCan", { count: selected.length })}</p>
            </div>
          )}
          {mode === "leave" && <p>{richText("groupSettings.leaveConfirm", { title: <strong>{title}</strong> })}</p>}
          {mode === "clear_announcement" && <p>{t("groupSettings.clearAnnouncementEveryoneGroupWechat")}</p>}
          {mode === "mute" && (
            <p>
              {richText(group?.muted === true ? "groupSettings.turnNotificationsOnFor" : "groupSettings.muteNotificationsFor", {
                title: <strong>{title}</strong>,
              })}
            </p>
          )}
          <div className="group-edit-footer">
            <button type="button" className="secondary" onClick={close}>
              {t("groupSettings.cancel")}
            </button>
            <button
              type="submit"
              className={`primary ${mode === "leave" || mode === "remove_members" ? "danger" : ""}`}
              disabled={
                blocked ||
                (mode === "rename" && !draft.trim()) ||
                (textMode && new TextEncoder().encode(draft).length > 512) ||
                (memberMode && !selected.length)
              }
            >
              {mode === "leave"
                ? t("groupSettings.leaveGroup")
                : mode === "clear_announcement"
                  ? t("groupSettings.clearAnnouncement")
                  : memberMode
                    ? mode === "add_members"
                      ? t("groupSettings.addMembers")
                      : t("groupSettings.removeMembers")
                    : t("groupSettings.saveChanges")}
            </button>
          </div>
        </form>
      )}
      {connection.simulator && <p className="field-help">{t("groupSettings.simulatorAccountNoRealWechat")}</p>}
    </dialog>
  );
}
