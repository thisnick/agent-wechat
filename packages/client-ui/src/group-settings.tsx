import { useCallback, useEffect, useRef, useState, useSyncExternalStore } from "react";
import { isNativeTombstone, type NativeGroup, type NativeGroupMember, type NativeOperation } from "@agent-wechat/shared";
import { HubAvatar } from "./avatars.tsx";
import type { Connection } from "./connection.ts";
import type { ContactCardTarget } from "./contact-requests.tsx";
import { groupEnded, type GroupAction } from "./group-creation.ts";
import { groupSettingOutcomeError, waitGroupSettingOperation } from "./group-extras-helpers.ts";
import { GroupQrDialog } from "./group-qr-dialog.tsx";
import { GroupAnnouncementDialog, GroupEditDialog, GroupRemarkDialog, GroupResult } from "./group-settings-dialogs.tsx";
import { t } from "./i18n.ts";
import { inventory, pause, readableError } from "./session.ts";
import { Icon } from "./ui.tsx";
import "./group-settings.css";

export { GroupResult };

export function GroupSettings({
  connection,
  account,
  groupId,
  title,
  onOpenContact,
}: {
  connection: Connection;
  account: string;
  groupId: string;
  title: string;
  onOpenContact?: (contact: ContactCardTarget) => void;
}) {
  const session = connection.session;
  const state = useSyncExternalStore(session.subscribe, session.snapshot);
  const model = connection.groupCreation(account, groupId);
  const operation = useSyncExternalStore(model.subscribe, model.snapshot);
  const [group, setGroup] = useState<NativeGroup | null>(null);
  const [members, setMembers] = useState<NativeGroupMember[]>([]);
  const [error, setError] = useState("");
  const [refreshing, setRefreshing] = useState(false);
  const [mode, setMode] = useState<GroupAction["action"] | "result" | null>(null);
  const [remarkOpen, setRemarkOpen] = useState(false);
  const [announcementOpen, setAnnouncementOpen] = useState(false);
  const [qrOpen, setQrOpen] = useState(false);
  const [savingContacts, setSavingContacts] = useState(false);
  const [savedPreview, setSavedPreview] = useState<boolean | null>(null);
  const [saveContactsError, setSaveContactsError] = useState("");
  const lifetime = useRef<AbortController | null>(null);
  const saveContactsAbort = useRef<AbortController | null>(null);
  const loadNumber = useRef(0);

  const sharedName = group?.name === undefined ? (group?.displayName === groupId ? null : group?.displayName) : group.name;
  const qrDisplayName = group?.remark || sharedName || title;
  const own = state.accounts.find((item) => item.id === account)?.ownUsername;
  const capabilities = Array.isArray(state.capabilities.groupMutations) ? state.capabilities.groupMutations : [];
  const pinOrMutePending =
    ["pin", "mute"].includes(operation.receipt?.input.action ?? "") &&
    (!groupEnded(operation.receipt?.operation) || operation.receipt?.operation?.state === "needs_review");
  const enabled = (action: GroupAction["action"] | "remark" | "save_to_contacts") =>
    state.connected &&
    !pinOrMutePending &&
    group?.isInGroup === true &&
    (action === "mute"
      ? Array.isArray(state.capabilities.threadNotificationTargets) && state.capabilities.threadNotificationTargets.includes("group")
      : capabilities.includes(action));

  const load = useCallback(async () => {
    const number = ++loadNumber.current;
    const signal = lifetime.current?.signal;
    const [info, roster] = await Promise.all([
      session.client.group(account, groupId, signal),
      inventory((cursor) => session.client.groupMembers(account, groupId, { limit: 200, cursor }, signal)),
    ]);
    if (!signal || signal.aborted || number !== loadNumber.current || session.snapshot().account !== account) return;
    setGroup(info);
    setMembers(roster.items.filter((member) => !isNativeTombstone(member)) as NativeGroupMember[]);
  }, [account, groupId, session]);

  useEffect(() => {
    const controller = new AbortController();
    lifetime.current = controller;
    setMode(null);
    setRemarkOpen(false);
    setAnnouncementOpen(false);
    setQrOpen(false);
    setError("");
    setSaveContactsError("");
    setSavedPreview(null);
    setSavingContacts(false);
    return () => {
      controller.abort();
      saveContactsAbort.current?.abort();
      loadNumber.current++;
    };
  }, [account, groupId]);

  useEffect(() => {
    void load().catch((cause) => {
      if (!lifetime.current?.signal.aborted) setError(readableError(cause));
    });
  }, [load, state.selectedGroup, state.contacts]);

  const receiptAction = operation.receipt?.input.action;
  const receiptState = operation.receipt?.operation?.state;
  const receiptOperation = operation.receipt?.operation;
  useEffect(() => {
    if (!["pin", "mute"].includes(receiptAction ?? "") && receiptState && groupEnded(receiptOperation)) {
      void load().catch((cause) => {
        if (!lifetime.current?.signal.aborted) setError(readableError(cause));
      });
      void session.refresh().catch((cause) => {
        if (!lifetime.current?.signal.aborted) setError(readableError(cause));
      });
    }
  }, [load, receiptAction, receiptOperation, receiptState, session]);

  async function waitMetadata(value: NativeOperation) {
    const signal = lifetime.current?.signal;
    if (!signal) return;
    const end = Date.now() + 125_000;
    while (!signal.aborted && Date.now() < end) {
      const item = await session.client.operation(account, value.id, signal);
      if (item.state === "succeeded") return;
      if (["failed", "cancelled", "needs_review", "expired"].includes(item.state)) throw new Error(t("groupSettings.groupRefreshDidNotFinish"));
      await pause(700, signal);
    }
    throw new Error(t("groupSettings.groupRefreshStillPendingTry"));
  }

  async function refresh() {
    if (refreshing) return;
    setRefreshing(true);
    setError("");
    setSaveContactsError("");
    try {
      await waitMetadata(await session.client.refreshGroup(account, groupId));
      if (lifetime.current?.signal.aborted) return;
      await waitMetadata(await session.client.refreshGroupMembers(account, groupId));
      await load();
      await session.refresh();
    } catch (cause) {
      if (!lifetime.current?.signal.aborted) setError(readableError(cause));
    } finally {
      if (!lifetime.current?.signal.aborted) setRefreshing(false);
    }
  }

  function edit(action: GroupAction["action"]) {
    if (operation.receipt && ["pin", "mute"].includes(operation.receipt.input.action)) {
      if (!groupEnded(operation.receipt.operation) || operation.receipt.operation?.state === "needs_review") return;
      model.clear();
    } else if (operation.receipt) {
      setMode("result");
      return;
    }
    setMode(action);
  }

  function openAnnouncement() {
    if (operation.receipt && ["pin", "mute"].includes(operation.receipt.input.action)) {
      if (!groupEnded(operation.receipt.operation) || operation.receipt.operation?.state === "needs_review") return;
      model.clear();
    } else if (operation.receipt && operation.receipt.input.action !== "set_announcement") {
      setMode("result");
      return;
    }
    setAnnouncementOpen(true);
  }

  async function toggleSavedToContacts() {
    if (typeof group?.savedToContacts !== "boolean" || savingContacts || refreshing || !enabled("save_to_contacts")) return;
    const next = !group.savedToContacts;
    saveContactsAbort.current?.abort();
    const controller = new AbortController();
    saveContactsAbort.current = controller;
    setSavingContacts(true);
    setSavedPreview(next);
    setSaveContactsError("");
    try {
      const started = await session.client.setGroupSavedToContacts(account, groupId, next, controller.signal);
      const settled = await waitGroupSettingOperation(session.client, account, started, controller.signal);
      if (controller.signal.aborted) return;
      const outcomeError = groupSettingOutcomeError(settled, "save_to_contacts");
      if (outcomeError) {
        setSaveContactsError(outcomeError);
        return;
      }
      await load();
      await session.refresh();
    } catch (cause) {
      if (!controller.signal.aborted) setSaveContactsError(readableError(cause));
    } finally {
      if (!controller.signal.aborted) {
        setSavingContacts(false);
        setSavedPreview(null);
      }
    }
  }

  const savedKnown = typeof group?.savedToContacts === "boolean";
  const savedDisplayed = savedPreview ?? (savedKnown ? group.savedToContacts : null);
  const canOpenQr = state.connected && group?.isInGroup === true && state.capabilities.groupQrCode === true && !refreshing;
  const hasGroupReceipt = !!operation.receipt && !["pin", "mute", "fold"].includes(operation.receipt.input.action);

  return (
    <>
      <div className="detail-section group-settings">
        <div className="group-section-head">
          <div className="section-head">{t("groupSettings.groupSettings")}</div>
          <button type="button" className="text-button" disabled={refreshing || !state.connected} onClick={() => void refresh()}>
            {refreshing ? t("groupSettings.refreshing") : t("groupSettings.refreshGroup")}
          </button>
        </div>
        {group?.isInGroup === false ? (
          <p className="group-membership">{t("groupSettings.noLongerGroup")}</p>
        ) : (
          group?.isInGroup !== true && <p className="field-help">{t("groupSettings.membershipUnconfirmedRefreshBeforeMaking")}</p>
        )}
        <div className="group-setting-row">
          <span>
            {t("groupSettings.groupName")}
            <strong>{sharedName || t("groupSettings.unnamedGroup")}</strong>
          </span>
          <button type="button" disabled={!enabled("rename") || refreshing} aria-label={t("groupSettings.editGroupName")} onClick={() => edit("rename")}>
            {t("groupSettings.edit")}
          </button>
        </div>
        <div className="group-setting-row">
          <span>
            {t("groupSettings.groupRemark")}
            <strong className={group?.remark ? undefined : "group-setting-empty"}>{group?.remark || t("groupSettings.noRemark")}</strong>
          </span>
          <button type="button" disabled={!enabled("remark") || refreshing} aria-label={t("groupSettings.editGroupRemark")} onClick={() => setRemarkOpen(true)}>
            {t("groupSettings.edit")}
          </button>
        </div>
        <div className="group-setting-row">
          <span>
            {t("groupSettings.myNameGroup")}
            <strong>{group?.myDisplayName || t("groupSettings.usingProfileName")}</strong>
          </span>
          <button type="button" disabled={!enabled("my_name") || refreshing} aria-label={t("groupSettings.editMyNameGroup")} onClick={() => edit("my_name")}>
            {t("groupSettings.edit")}
          </button>
        </div>
        <div className="group-announcement">
          <div className="section-head">{t("groupSettings.announcement")}</div>
          <p>
            {group?.announcement === null || group?.announcement === undefined
              ? t("groupSettings.notAvailableSavedView")
              : group.announcement || t("groupSettings.noAnnouncement")}
          </p>
          {(group?.canMentionAll === true || !!group?.announcement) && (
            <div className="group-announcement-actions">
              {group?.canMentionAll === true && (
                <button type="button" disabled={!enabled("set_announcement") || refreshing} onClick={openAnnouncement}>
                  {group.announcement ? t("groupSettings.editAnnouncement") : t("groupSettings.publishAnnouncement")}
                </button>
              )}
              {!!group?.announcement && (
                <button type="button" disabled={!enabled("clear_announcement") || refreshing} onClick={() => edit("clear_announcement")}>
                  {t("groupSettings.clearAnnouncement")}
                </button>
              )}
            </div>
          )}
        </div>
        <button type="button" className="group-qr-row" disabled={!canOpenQr} onClick={() => setQrOpen(true)}>
          <span>{t("groupSettings.groupQrCode")}</span>
          <span className="group-qr-row-trail" aria-hidden="true">
            <Icon name="qr-code" />
            <Icon name="chevron" />
          </span>
        </button>
        {savedKnown ? (
          <button
            type="button"
            className="group-toggle"
            role="switch"
            aria-checked={savedDisplayed === true}
            aria-label={t("groupSettings.saveToContacts")}
            aria-busy={savingContacts}
            disabled={!enabled("save_to_contacts") || savingContacts || refreshing}
            onClick={() => void toggleSavedToContacts()}
          >
            <span>{t("groupSettings.saveToContacts")}</span>
            {savingContacts && <span className="pin-spinner" aria-hidden="true" />}
            <span className={`toggle-track ${savedDisplayed ? "on" : ""}`} aria-hidden="true">
              <i />
            </span>
          </button>
        ) : (
          <button type="button" className="group-toggle" aria-label={t("groupSettings.saveToContactsUnavailable")} disabled>
            <span>{t("groupSettings.saveToContacts")}</span>
            <span className="toggle-track unknown" aria-hidden="true">
              <span>−</span>
            </span>
          </button>
        )}
        {saveContactsError && (
          <p className="attachment-error group-save-error" role="alert">
            {saveContactsError}
          </p>
        )}
        {hasGroupReceipt && (
          <button
            type="button"
            className="secondary group-pending"
            onClick={() => {
              if (operation.receipt?.input.action === "set_announcement") setAnnouncementOpen(true);
              else setMode("result");
            }}
          >
            {t("groupSettings.viewLastGroupChange")}
          </button>
        )}
        <button type="button" className="group-leave" disabled={!enabled("leave") || refreshing} onClick={() => edit("leave")}>
          {t("groupSettings.leaveGroup")}
        </button>
        {error && (
          <p className="attachment-error" role="alert">
            {error}
          </p>
        )}
      </div>
      <div className="detail-section group-settings">
        <div className="group-section-head">
          <div className="section-head">
            {t("groupSettings.members")} <small>{members.length}</small>
          </div>
          <div className="group-member-actions">
            <button type="button" disabled={!enabled("add_members") || refreshing} onClick={() => edit("add_members")}>
              {t("groupSettings.add")}
            </button>
            <button
              type="button"
              disabled={!enabled("remove_members") || refreshing || !members.some((member) => member.id !== own)}
              onClick={() => edit("remove_members")}
            >
              {t("groupSettings.remove")}
            </button>
          </div>
        </div>
        {members.map((member) => {
          const isSelf = member.id === own;
          const label = member.roomDisplayName || member.displayName || member.username || member.id;
          const content = (
            <>
              <HubAvatar connection={connection} account={account} username={member.username || member.id} name={member.displayName || member.id} />
              <span>
                {label}
                {isSelf && <small> {t("groupSettings.you")}</small>}
              </span>
            </>
          );
          if (isSelf || member.id === "filehelper" || !onOpenContact) {
            return (
              <div key={member.id} className="member">
                {content}
              </div>
            );
          }
          return (
            <button
              key={member.id}
              type="button"
              className="member member-button"
              aria-label={t("contactsUi.detailsFor", { name: label })}
              title={t("contactsUi.detailsFor", { name: label })}
              onClick={() =>
                onOpenContact({
                  id: member.id,
                  displayName: member.nickname || member.displayName || member.roomDisplayName || member.username || member.id,
                  nickname: member.nickname,
                  alias: member.alias,
                  groupId,
                })
              }
            >
              {content}
              <Icon name="chevron" />
            </button>
          );
        })}
      </div>
      {mode && (
        <GroupEditDialog
          connection={connection}
          account={account}
          groupId={groupId}
          title={title}
          group={group}
          members={members}
          contacts={state.contacts}
          own={own}
          model={model}
          mode={mode}
          enabled={enabled}
          refreshing={refreshing}
          close={() => setMode(null)}
        />
      )}
      {remarkOpen && (
        <GroupRemarkDialog
          connection={connection}
          account={account}
          groupId={groupId}
          currentRemark={group?.remark ?? ""}
          onSaved={async () => {
            await load();
            await session.refresh();
          }}
          close={() => setRemarkOpen(false)}
        />
      )}
      {announcementOpen && (
        <GroupAnnouncementDialog
          connection={connection}
          groupId={groupId}
          model={model}
          initialText={group?.announcement ?? ""}
          canPublish={enabled("set_announcement") && !refreshing}
          close={() => setAnnouncementOpen(false)}
        />
      )}
      {qrOpen && <GroupQrDialog connection={connection} account={account} groupId={groupId} groupName={qrDisplayName} close={() => setQrOpen(false)} />}
    </>
  );
}
