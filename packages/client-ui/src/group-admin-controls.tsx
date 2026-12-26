import { useEffect, useId, useRef, useState } from "react";
import type { NativeGroup, NativeGroupMember } from "@agent-wechat/shared";
import { HubAvatar } from "./avatars.tsx";
import type { Connection } from "./connection.ts";
import {
  canManageGroupAdministration,
  describeGroupAdminError,
  groupNonOwnerAdministratorIds,
  isOrdinaryGroupId,
  MAX_GROUP_ADMINISTRATORS,
} from "./group-admin-helpers.ts";
import { t } from "./i18n.ts";
import { InfoPopover } from "./info-popover.tsx";
import { Dialog } from "./primitives/dialog.tsx";
import { ModalHeader } from "./primitives/modal-header.tsx";
import { Switch } from "./primitives/switch.tsx";
import { Icon } from "./ui.tsx";
import "./group-admin.css";

type ApprovalErrorState = {
  message: string;
  uncertain: boolean;
  attemptedRequired?: boolean;
};

type AdminDialogErrorState = {
  message: string;
  uncertain: boolean;
  retry?: { memberId: string; makeAdmin: boolean };
};

/**
 * Join approval switch (or read-only indicator for non-owners) and owner-only
 * Administrators management row + modal dialog inside GroupSettings.
 */
export function GroupAdminControls({
  connection,
  account,
  groupId,
  group,
  members,
  own,
  connected,
  refreshing,
  onRefreshGroup,
  onPatchGroup,
}: {
  connection: Connection;
  account: string;
  groupId: string;
  group: NativeGroup | null;
  members: NativeGroupMember[];
  own?: string | null;
  connected: boolean;
  refreshing: boolean;
  onRefreshGroup: () => Promise<void>;
  onPatchGroup: (patch: Partial<NativeGroup>) => Promise<void>;
}) {
  const [savingApproval, setSavingApproval] = useState(false);
  const [approvalPreview, setApprovalPreview] = useState<boolean | null>(null);
  const [approvalError, setApprovalError] = useState<ApprovalErrorState | null>(null);
  const [adminsOpen, setAdminsOpen] = useState(false);
  const abortRef = useRef<AbortController | null>(null);
  const targetRef = useRef(`${account}:${groupId}`);

  useEffect(() => {
    const nextTarget = `${account}:${groupId}`;
    if (targetRef.current !== nextTarget) {
      targetRef.current = nextTarget;
      abortRef.current?.abort();
      setSavingApproval(false);
      setApprovalPreview(null);
      setApprovalError(null);
      setAdminsOpen(false);
    }
    return () => {
      abortRef.current?.abort();
    };
  }, [account, groupId]);

  if (!isOrdinaryGroupId(groupId) || !group) return null;

  const canManage = canManageGroupAdministration(group, own, connection.auth);
  const approvalKnown = typeof group.joinApproval === "boolean";
  const approvalDisplayed = approvalPreview ?? (approvalKnown ? group.joinApproval === true : false);
  const knownAdminIds = groupNonOwnerAdministratorIds(group);
  const adminCount = knownAdminIds ? knownAdminIds.length : null;

  async function saveJoinApproval(required: boolean) {
    if (!canManage || !connected || savingApproval || refreshing) return;
    abortRef.current?.abort();
    const controller = new AbortController();
    abortRef.current = controller;
    setSavingApproval(true);
    setApprovalPreview(required);
    setApprovalError(null);
    try {
      const updated = await connection.session.client.setGroupJoinApproval(account, groupId, required, controller.signal);
      if (controller.signal.aborted) return;
      await onPatchGroup({ joinApproval: updated.required });
    } catch (cause) {
      if (controller.signal.aborted) return;
      const info = describeGroupAdminError(cause, "join_approval");
      setApprovalError({
        message: info.message,
        uncertain: info.uncertain,
        ...(info.uncertain ? { attemptedRequired: required } : {}),
      });
    } finally {
      if (!controller.signal.aborted) {
        setSavingApproval(false);
        setApprovalPreview(null);
      }
    }
  }

  return (
    <>
      <div className="group-approval-row">
        <span className="group-approval-label">
          <span>{t("groupAdmin.joinApproval")}</span>
          <InfoPopover label={t("groupAdmin.aboutJoinApproval")} description={t("groupAdmin.joinApprovalHelp")} align="end" />
        </span>
        {canManage ? (
          <Switch
            checked={approvalDisplayed}
            unknown={!approvalKnown}
            label={approvalKnown ? t("groupAdmin.joinApproval") : t("groupAdmin.joinApprovalUnavailable")}
            aria-busy={approvalKnown ? savingApproval : undefined}
            disabled={!approvalKnown || !connected || savingApproval || refreshing}
            loading={approvalKnown && savingApproval}
            onToggle={approvalKnown ? () => void saveJoinApproval(!group.joinApproval) : undefined}
          />
        ) : (
          <span className="group-approval-readonly">
            {group.joinApproval === true ? t("groupAdmin.on") : group.joinApproval === false ? t("groupAdmin.off") : t("groupAdmin.unavailable")}
          </span>
        )}
      </div>

      {canManage && (
        <button type="button" className="group-admins-row" disabled={!connected || refreshing} onClick={() => setAdminsOpen(true)}>
          <span>{t("groupAdmin.administrators")}</span>
          <span className="group-admins-trail">
            <span>{adminCount === null ? "—" : String(adminCount)}</span>
            <Icon name="chevron" />
          </span>
        </button>
      )}

      {approvalError && (
        <div className="group-admin-error" role="alert">
          <span className="group-admin-error-copy">{approvalError.message}</span>
          {approvalError.uncertain && (
            <span className="group-admin-error-actions">
              {approvalError.attemptedRequired !== undefined && (
                <button
                  type="button"
                  className="group-admin-error-action"
                  disabled={savingApproval || !connected || refreshing}
                  onClick={() => {
                    const required = approvalError.attemptedRequired;
                    if (required !== undefined) void saveJoinApproval(required);
                  }}
                >
                  {t("groupAdmin.tryAgain")}
                </button>
              )}
              <button
                type="button"
                className="group-admin-error-action"
                disabled={savingApproval || !connected || refreshing}
                onClick={() => {
                  setApprovalError(null);
                  void onRefreshGroup();
                }}
              >
                {t("groupAdmin.refresh")}
              </button>
            </span>
          )}
        </div>
      )}

      {adminsOpen && canManage && (
        <GroupAdminsDialog
          connection={connection}
          account={account}
          groupId={groupId}
          group={group}
          members={members}
          connected={connected}
          refreshing={refreshing}
          onRefreshGroup={onRefreshGroup}
          onPatchGroup={onPatchGroup}
          close={() => setAdminsOpen(false)}
        />
      )}
    </>
  );
}

function GroupAdminsDialog({
  connection,
  account,
  groupId,
  group,
  members,
  connected,
  refreshing,
  onRefreshGroup,
  onPatchGroup,
  close,
}: {
  connection: Connection;
  account: string;
  groupId: string;
  group: NativeGroup;
  members: NativeGroupMember[];
  connected: boolean;
  refreshing: boolean;
  onRefreshGroup: () => Promise<void>;
  onPatchGroup: (patch: Partial<NativeGroup>) => Promise<void>;
  close: () => void;
}) {
  const titleId = useId();
  const doneRef = useRef<HTMLButtonElement>(null);
  const abortRef = useRef<AbortController | null>(null);
  const [busyMemberId, setBusyMemberId] = useState<string | null>(null);
  const [error, setError] = useState<AdminDialogErrorState | null>(null);

  useEffect(() => () => abortRef.current?.abort(), []);

  const knownAdminIds = groupNonOwnerAdministratorIds(group);
  const adminIdsKnown = knownAdminIds !== null;
  const adminIds = knownAdminIds ?? [];
  const adminSet = new Set(adminIds);
  const candidates = members.filter((member) => member.id !== group.ownerId);
  const atLimit = adminIds.length >= MAX_GROUP_ADMINISTRATORS;

  async function toggleAdmin(memberId: string, makeAdmin: boolean) {
    if (!connected || refreshing || busyMemberId !== null) return;
    if (makeAdmin && adminIds.length >= MAX_GROUP_ADMINISTRATORS) {
      setError({ message: t("groupAdmin.limitReached", { max: MAX_GROUP_ADMINISTRATORS }), uncertain: false });
      return;
    }
    abortRef.current?.abort();
    const controller = new AbortController();
    abortRef.current = controller;
    setBusyMemberId(memberId);
    setError(null);
    try {
      const updated = makeAdmin
        ? await connection.session.client.addGroupAdministrator(account, groupId, memberId, controller.signal)
        : await connection.session.client.removeGroupAdministrator(account, groupId, memberId, controller.signal);
      if (controller.signal.aborted) return;
      await onPatchGroup({ administratorIds: updated.administratorIds });
    } catch (cause) {
      if (controller.signal.aborted) return;
      const info = describeGroupAdminError(cause, "administrator");
      setError({
        message: info.message,
        uncertain: info.uncertain,
        ...(info.uncertain ? { retry: { memberId, makeAdmin } } : {}),
      });
    } finally {
      if (!controller.signal.aborted) {
        setBusyMemberId(null);
      }
    }
  }

  return (
    <Dialog
      className="group-admins-dialog"
      size="sm"
      labelledBy={titleId}
      initialFocusRef={doneRef}
      closeOnBackdrop={false}
      closeDisabled={busyMemberId !== null}
      onClose={() => {
        if (busyMemberId === null) close();
      }}
    >
      <ModalHeader
        title={
          <span className="group-admins-title">
            <span>{t("groupAdmin.administrators")}</span>
            {adminIdsKnown && (
              <span className="group-admins-count">{t("groupPins.countOfMax", { count: adminIds.length, max: MAX_GROUP_ADMINISTRATORS })}</span>
            )}
          </span>
        }
        actions={
          <InfoPopover
            label={t("groupAdmin.aboutAdministrators")}
            description={t("groupAdmin.aboutAdministratorsHelp", { max: MAX_GROUP_ADMINISTRATORS })}
            align="end"
          />
        }
        titleId={titleId}
        onClose={close}
        closeLabel={t("groupAdmin.closeAdministrators")}
        closeDisabled={busyMemberId !== null}
      />

      {!adminIdsKnown ? (
        <div className="group-admins-unavailable">
          <p>{t("groupAdmin.administratorsUnavailable")}</p>
          <button type="button" className="secondary" disabled={!connected || refreshing} onClick={() => void onRefreshGroup()}>
            {refreshing ? t("groupSettings.refreshing") : t("groupSettings.refreshGroup")}
          </button>
        </div>
      ) : candidates.length === 0 ? (
        <p className="group-admins-empty">{t("groupAdmin.noOtherMembers")}</p>
      ) : (
        <>
          <div className="group-admins-list">
            {candidates.map((member) => {
              const isAdmin = adminSet.has(member.id);
              const label = member.roomDisplayName || member.displayName || member.username || member.id;
              const isSaving = busyMemberId === member.id;
              return (
                <div key={member.id} className="group-admin-picker-row">
                  <HubAvatar connection={connection} account={account} username={member.username || member.id} name={member.displayName || member.id} />
                  <div className="group-admin-picker-copy">
                    <strong>{label}</strong>
                    <small>{isAdmin ? t("groupAdmin.roleAdministrator") : t("groupAdmin.roleMember")}</small>
                  </div>
                  <Switch
                    checked={isAdmin}
                    loading={isSaving}
                    aria-busy={isSaving}
                    disabled={busyMemberId !== null || !connected || refreshing || (!isAdmin && atLimit)}
                    label={isAdmin ? t("groupAdmin.removeAdminFor", { name: label }) : t("groupAdmin.makeAdminFor", { name: label })}
                    onToggle={() => void toggleAdmin(member.id, !isAdmin)}
                  />
                </div>
              );
            })}
          </div>
          {atLimit && (
            <p className="group-admins-limit-note" role="status">
              {t("groupAdmin.limitReached", { max: MAX_GROUP_ADMINISTRATORS })}
            </p>
          )}
        </>
      )}

      {error && (
        <div className="group-admin-error" role="alert">
          <span className="group-admin-error-copy">{error.message}</span>
          {error.uncertain && (
            <span className="group-admin-error-actions">
              {error.retry && (
                <button
                  type="button"
                  className="group-admin-error-action"
                  disabled={busyMemberId !== null || !connected || refreshing}
                  onClick={() => {
                    const retry = error.retry;
                    if (retry) void toggleAdmin(retry.memberId, retry.makeAdmin);
                  }}
                >
                  {t("groupAdmin.tryAgain")}
                </button>
              )}
              <button
                type="button"
                className="group-admin-error-action"
                disabled={busyMemberId !== null || !connected || refreshing}
                onClick={() => {
                  setError(null);
                  void onRefreshGroup();
                }}
              >
                {t("groupAdmin.refresh")}
              </button>
            </span>
          )}
        </div>
      )}

      <div className="group-admins-footer">
        <button ref={doneRef} type="button" className="primary" disabled={busyMemberId !== null} onClick={close}>
          {t("groupSettings.done")}
        </button>
      </div>
    </Dialog>
  );
}
