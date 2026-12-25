import type { NativeGroup, NativeGroupMember } from "@agent-wechat/shared";
import { HubAvatar } from "./avatars.tsx";
import type { Connection } from "./connection.ts";
import type { ContactCardTarget } from "./contact-requests.tsx";
import { groupMemberRole } from "./group-admin-helpers.ts";
import { t } from "./i18n.ts";
import { Icon } from "./ui.tsx";

/**
 * Group member list inside Conversation details, with Add/Remove triggers and
 * Owner/Admin role pills. Clicking any non-self member opens the shared ContactCard.
 */
export function GroupMembersSection({
  connection,
  account,
  groupId,
  group,
  members,
  own,
  canAdd,
  canRemove,
  onAdd,
  onRemove,
  onOpenContact,
}: {
  connection: Connection;
  account: string;
  groupId: string;
  group: NativeGroup | null;
  members: NativeGroupMember[];
  own?: string | null;
  canAdd: boolean;
  canRemove: boolean;
  onAdd: () => void;
  onRemove: () => void;
  onOpenContact?: (contact: ContactCardTarget) => void;
}) {
  return (
    <div className="detail-section group-settings">
      <div className="group-section-head">
        <div className="section-head">
          {t("groupSettings.members")} <small>{members.length}</small>
        </div>
        <div className="group-member-actions">
          <button type="button" disabled={!canAdd} onClick={onAdd}>
            {t("groupSettings.add")}
          </button>
          <button type="button" disabled={!canRemove || !members.some((member) => member.id !== own)} onClick={onRemove}>
            {t("groupSettings.remove")}
          </button>
        </div>
      </div>
      {members.map((member) => {
        const isSelf = member.id === own;
        const label = member.roomDisplayName || member.displayName || member.username || member.id;
        const role = groupMemberRole(group, member.id);
        const content = (
          <>
            <HubAvatar connection={connection} account={account} username={member.username || member.id} name={member.displayName || member.id} />
            <span>
              {label}
              {isSelf && <small> {t("groupSettings.you")}</small>}
              {role === "owner" && <span className="member-role-badge is-owner">{t("groupAdmin.roleOwner")}</span>}
              {role === "admin" && <span className="member-role-badge is-admin">{t("groupAdmin.roleAdmin")}</span>}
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
  );
}
