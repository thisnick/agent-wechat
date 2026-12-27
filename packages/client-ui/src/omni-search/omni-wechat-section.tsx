import { Command } from "cmdk";
import { AlertCircle, BadgeCheck, Globe, Newspaper, Search, UserPlus } from "lucide-react";
import type { NativeContactSearch, OfficialAccountSearchResult } from "@agent-wechat/shared";
import { requestAction, requestLabel } from "../contact-requests.tsx";
import { emojiText } from "../emoji-text.ts";
import { t } from "../i18n.ts";
import { officialAccountKindLabel } from "../official-accounts/official-accounts-sidebar.tsx";
import { Spinner } from "../primitives/spinner.tsx";
import { Icon } from "../ui.tsx";
import type { WechatLookupEntryState, WechatLookupTarget } from "./omni-search-types.ts";

function KindTag({ target }: { target: WechatLookupTarget }) {
  return (
    <span className={`omni-kind-tag ${target === "person" ? "is-person" : "is-official"}`}>
      {target === "person" ? t("omniSearch.tagPerson") : t("omniSearch.tagOfficialAccount")}
    </span>
  );
}

function PersonFoundRow({ result, onSelect }: { result: NativeContactSearch; onSelect: (result: NativeContactSearch) => void }) {
  const statusText = result.contactId ? t("omniSearch.alreadyInFriends") : result.request ? requestLabel(result.request) : undefined;
  const actionLabel = result.contactId ? (
    <>
      <Icon name="chat" />
      {t("contactsUi.message")}
    </>
  ) : result.request ? (
    requestAction(result.request)
  ) : result.recipientRef ? (
    t("contactsUi.addContact")
  ) : (
    t("contactsUi.view")
  );
  const isPrimary = !result.contactId && !result.request && Boolean(result.recipientRef);

  return (
    <Command.Item value="wechat:person:found" onSelect={() => onSelect(result)}>
      <span className="omni-thumb" aria-hidden="true">
        <UserPlus size={15} strokeWidth={1.75} />
      </span>
      <span className="omni-result-copy">
        <span className="omni-title-line">
          <strong>{emojiText(result.displayName)}</strong>
          <KindTag target="person" />
          {statusText && <span className="omni-status-pill">{statusText}</span>}
        </span>
      </span>
      <span className={`omni-action${isPrimary ? " is-primary" : ""}`}>{actionLabel}</span>
    </Command.Item>
  );
}

function OfficialAccountFoundRow({ result, onSelect }: { result: OfficialAccountSearchResult; onSelect: (result: OfficialAccountSearchResult) => void }) {
  const subtitle = result.signature?.trim() || result.alias?.trim() || undefined;
  const alreadyFollowed = Boolean(result.followed && result.existingAccountId);

  return (
    <Command.Item value="wechat:official_account:found" onSelect={() => onSelect(result)}>
      <span className="omni-thumb" aria-hidden="true">
        <Newspaper size={15} strokeWidth={1.75} />
      </span>
      <span className="omni-result-copy">
        <span className="omni-title-line">
          <strong>{emojiText(result.displayName)}</strong>
          {result.verified && (
            <span className="omni-verified-icon" aria-hidden="true">
              <BadgeCheck size={13} />
            </span>
          )}
          <KindTag target="official_account" />
          <span className="omni-result-tag">{officialAccountKindLabel(result.kind)}</span>
          {alreadyFollowed && <span className="omni-status-pill">{t("officialAccounts.alreadyFollowed")}</span>}
        </span>
        {subtitle && <span className="omni-message-snippet">{emojiText(subtitle)}</span>}
      </span>
      <span className={`omni-action${alreadyFollowed ? "" : " is-primary"}`}>
        {alreadyFollowed ? t("omniSearch.open") : t("officialAccounts.followAction")}
      </span>
    </Command.Item>
  );
}

/**
 * Strictly separated WeChat server lookup zone rendered below all local results.
 * Never merges returned results into local lists above, preventing any layout jump.
 * Both trigger rows and returned rows display clearly distinct `Person` and
 * `Official account` tags matching the app's pill style.
 */
export function OmniWechatSection({
  query,
  targets,
  entries,
  cooldownRemaining,
  onLookup,
  onCancel,
  onSelectPerson,
  onSelectOfficialAccount,
}: {
  query: string;
  targets: readonly WechatLookupTarget[];
  entries: Record<WechatLookupTarget, WechatLookupEntryState>;
  cooldownRemaining: Record<WechatLookupTarget, boolean>;
  onLookup: (target: WechatLookupTarget) => void;
  onCancel: (target: WechatLookupTarget) => void;
  onSelectPerson: (result: NativeContactSearch) => void;
  onSelectOfficialAccount: (result: OfficialAccountSearchResult) => void;
}) {
  if (targets.length === 0) return null;

  return (
    <div className="omni-remote-zone">
      <Command.Group
        heading={
          <span className="omni-remote-head">
            <Globe size={13} strokeWidth={1.8} aria-hidden="true" />
            <span>{t("omniSearch.onWechat")}</span>
          </span>
        }
      >
        {targets.map((target) => {
          const entry = entries[target];

          if (entry.status === "idle") {
            return (
              <Command.Item key={target} value={`wechat:${target}:find`} onSelect={() => onLookup(target)}>
                <span className="omni-thumb" aria-hidden="true">
                  {target === "person" ? <UserPlus size={15} strokeWidth={1.75} /> : <Newspaper size={15} strokeWidth={1.75} />}
                </span>
                <span className="omni-result-copy">
                  <span className="omni-title-line">
                    <strong>
                      {target === "person" ? t("omniSearch.findPersonOnWechat", { query }) : t("omniSearch.findOfficialAccountOnWechat", { query })}
                    </strong>
                    <KindTag target={target} />
                  </span>
                </span>
                <span className="omni-action">
                  <Search size={12} aria-hidden="true" />
                  {t("omniSearch.searchAction")}
                </span>
              </Command.Item>
            );
          }

          if (entry.status === "loading") {
            return (
              <div key={target} className="omni-remote-status" role="status">
                <Spinner size="xs" />
                <span className="omni-remote-status-copy">
                  <span className="omni-remote-status-title">
                    <span>{t("contactsUi.searchingWechat")}</span>
                    <KindTag target={target} />
                  </span>
                  <span>{query}</span>
                </span>
                <button type="button" className="omni-action" onClick={() => onCancel(target)}>
                  {t("media.cancel")}
                </button>
              </div>
            );
          }

          if (entry.status === "found") {
            return entry.payload.target === "person" ? (
              <PersonFoundRow key={target} result={entry.payload.result} onSelect={onSelectPerson} />
            ) : (
              <OfficialAccountFoundRow key={target} result={entry.payload.result} onSelect={onSelectOfficialAccount} />
            );
          }

          if (entry.status === "not_found") {
            return (
              <div key={target} className="omni-remote-status" role="status">
                <span className="omni-remote-status-copy">
                  <span className="omni-remote-status-title">
                    <span>{target === "person" ? t("omniSearch.noPersonFound", { query }) : t("omniSearch.noOfficialAccountFound", { query })}</span>
                    <KindTag target={target} />
                  </span>
                </span>
              </div>
            );
          }

          if (entry.status === "unsupported") {
            return (
              <div key={target} className="omni-remote-status" role="status">
                <span className="omni-remote-status-copy">
                  <span className="omni-remote-status-title">
                    <span>{t("officialAccounts.hubUpdateTitle")}</span>
                    <KindTag target={target} />
                  </span>
                  <span>{t("officialAccounts.hubUpdateDescription")}</span>
                </span>
              </div>
            );
          }

          return (
            <div key={target} className="omni-remote-error" role="alert">
              <AlertCircle size={15} strokeWidth={1.8} aria-hidden="true" />
              <span className="omni-remote-error-copy">
                <span className="omni-title-line">
                  <KindTag target={target} />
                </span>
                <span>{entry.message}</span>
              </span>
              <button type="button" className="omni-action" disabled={cooldownRemaining[target]} onClick={() => onLookup(target)}>
                {t("omniSearch.tryAgain")}
              </button>
            </div>
          );
        })}
      </Command.Group>
    </div>
  );
}
