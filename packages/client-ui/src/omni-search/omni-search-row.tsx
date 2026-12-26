import { isClawBotChat } from "@agent-wechat/shared";
import { Command } from "cmdk";
import { BadgeCheck, BookOpen, MessageSquare, Newspaper, Users } from "lucide-react";
import { HubAvatar } from "../avatars.tsx";
import type { Connection } from "../connection.ts";
import { requestAction } from "../contact-requests.tsx";
import { emojiText } from "../emoji-text.ts";
import { FavoriteTypeIcon } from "../favorites/favorites-sidebar.tsx";
import { formatLocale, t } from "../i18n.ts";
import { officialAccountKindLabel } from "../official-accounts/official-accounts-sidebar.tsx";
import { Icon } from "../ui.tsx";
import type { LocalHit } from "./omni-search-types.ts";

function formatHitDate(iso: string | undefined, includeTime: boolean): string | null {
  if (!iso) return null;
  const date = new Date(iso);
  if (Number.isNaN(date.getTime())) return null;
  if (includeTime) {
    return date.toLocaleString(formatLocale(), {
      year: "numeric",
      month: "short",
      day: "numeric",
      hour: "numeric",
      minute: "2-digit",
    });
  }
  return date.toLocaleDateString(formatLocale(), {
    year: "numeric",
    month: "short",
    day: "numeric",
  });
}

function LocalHitThumb({ connection, account, hit }: { connection: Connection; account: string; hit: LocalHit }) {
  if (hit.kind === "contacts" || hit.kind === "otherPeople") {
    return (
      <span className="omni-thumb is-avatar" aria-hidden="true">
        <HubAvatar connection={connection} account={account} username={hit.id} name={hit.name} />
      </span>
    );
  }
  if (hit.kind === "officialAccounts") {
    return (
      <span className="omni-thumb is-avatar" aria-hidden="true">
        <HubAvatar connection={connection} account={account} username={hit.id} name={hit.name} />
      </span>
    );
  }
  if (hit.kind === "moments" && hit.moment) {
    return (
      <span className="omni-thumb is-avatar" aria-hidden="true">
        <HubAvatar connection={connection} account={account} username={hit.moment.author} name={hit.name} />
      </span>
    );
  }
  if (hit.kind === "groups") {
    return (
      <span className="omni-thumb" aria-hidden="true">
        <Users size={15} strokeWidth={1.75} />
      </span>
    );
  }
  if (hit.kind === "messages") {
    return (
      <span className="omni-thumb" aria-hidden="true">
        <MessageSquare size={15} strokeWidth={1.75} />
      </span>
    );
  }
  if (hit.kind === "favorites" && hit.favorite) {
    return (
      <span className="omni-thumb" aria-hidden="true">
        <FavoriteTypeIcon type={hit.favorite.type} size={15} />
      </span>
    );
  }
  if (hit.kind === "articles") {
    return (
      <span className="omni-thumb" aria-hidden="true">
        <BookOpen size={15} strokeWidth={1.75} />
      </span>
    );
  }
  return (
    <span className="omni-thumb" aria-hidden="true">
      <Newspaper size={15} strokeWidth={1.75} />
    </span>
  );
}

/** One local search result row across all 8 local OmniSearch types. */
export function OmniLocalResultRow({
  connection,
  account,
  hit,
  disabled = false,
  onActivate,
  onDetails,
  onOpenOfficialAccountChat,
  onOpenOfficialAccountProfile,
}: {
  connection: Connection;
  account: string;
  hit: LocalHit;
  disabled?: boolean;
  onActivate: (hit: LocalHit) => void;
  onDetails: (hit: LocalHit) => void;
  onOpenOfficialAccountChat: (officialAccountId: string) => void;
  onOpenOfficialAccountProfile: (officialAccountId: string) => void;
}) {
  const showSnippetClamp = hit.kind === "messages" || hit.kind === "moments" || hit.kind === "favorites" || hit.kind === "articles";
  const dateLabel = formatHitDate(hit.createdAt, hit.kind === "messages");

  return (
    <Command.Item key={`${hit.kind}:${hit.id}`} value={`${hit.kind}:${hit.id}`} disabled={disabled} onSelect={() => !disabled && onActivate(hit)}>
      <LocalHitThumb connection={connection} account={account} hit={hit} />
      <span className="omni-result-copy">
        <span className="omni-title-line">
          <strong>{emojiText(hit.name)}</strong>
          {hit.officialAccount?.verified && (
            <span className="omni-verified-icon" aria-hidden="true">
              <BadgeCheck size={13} />
            </span>
          )}
          {hit.officialAccount && <span className="omni-result-tag">{officialAccountKindLabel(hit.officialAccount.kind)}</span>}
        </span>
        {hit.subtitle && <span className={showSnippetClamp ? "omni-message-snippet" : undefined}>{emojiText(hit.subtitle)}</span>}
        {(dateLabel || hit.article || (hit.favorite && hit.favorite.tags.length > 0)) && (
          <span className="omni-result-meta">
            {hit.article && <span>{emojiText(hit.article.accountName)}</span>}
            {dateLabel && <time dateTime={hit.createdAt}>{dateLabel}</time>}
            {hit.favorite?.tags.slice(0, 2).map((tag) => (
              <span key={tag.id} className="omni-result-tag">
                {tag.name ?? `#${tag.id}`}
              </span>
            ))}
          </span>
        )}
      </span>

      {(hit.kind === "contacts" || hit.kind === "otherPeople") && (!hit.request || hit.request.isContact) ? (
        <span className="omni-result-actions">
          {hit.kind === "contacts" && (
            <button
              type="button"
              className="omni-action"
              disabled={disabled}
              tabIndex={disabled ? -1 : undefined}
              onClick={(event) => {
                event.stopPropagation();
                onActivate(hit);
              }}
            >
              <Icon name="chat" />
              {t("contactsUi.message")}
            </button>
          )}
          {!isClawBotChat(hit.id) && (
            <button
              type="button"
              className="omni-action is-icon-only"
              disabled={disabled}
              tabIndex={disabled ? -1 : undefined}
              aria-label={t("contactsUi.detailsFor", { name: hit.name })}
              onKeyDown={(event) => {
                if (event.key === "Enter" || event.key === " ") event.stopPropagation();
              }}
              onClick={(event) => {
                event.stopPropagation();
                onDetails(hit);
              }}
            >
              <Icon name="panel" />
            </button>
          )}
        </span>
      ) : hit.kind === "officialAccounts" ? (
        <span className="omni-result-actions">
          <button
            type="button"
            className="omni-action"
            disabled={disabled}
            tabIndex={disabled ? -1 : undefined}
            onClick={(event) => {
              event.stopPropagation();
              onActivate(hit);
            }}
          >
            {t("omniSearch.open")}
          </button>
          <button
            type="button"
            className="omni-action is-icon-only"
            disabled={disabled}
            tabIndex={disabled ? -1 : undefined}
            aria-label={t("officialAccounts.openChat")}
            onKeyDown={(event) => {
              if (event.key === "Enter" || event.key === " ") event.stopPropagation();
            }}
            onClick={(event) => {
              event.stopPropagation();
              onOpenOfficialAccountChat(hit.id);
            }}
          >
            <Icon name="chat" />
          </button>
        </span>
      ) : hit.kind === "articles" && hit.article ? (
        <span className="omni-result-actions">
          <span className="omni-action">{hit.article.item.articleReadable ? t("omniSearch.read") : t("omniSearch.open")}</span>
          <button
            type="button"
            className="omni-action is-icon-only"
            disabled={disabled}
            tabIndex={disabled ? -1 : undefined}
            aria-label={t("officialAccounts.openAccount")}
            onKeyDown={(event) => {
              if (event.key === "Enter" || event.key === " ") event.stopPropagation();
            }}
            onClick={(event) => {
              event.stopPropagation();
              if (hit.article) onOpenOfficialAccountProfile(hit.article.accountId);
            }}
          >
            <Newspaper size={13} aria-hidden="true" />
          </button>
        </span>
      ) : (
        <span className="omni-action">
          {hit.request ? (
            requestAction(hit.request)
          ) : hit.kind === "messages" ? (
            t("contactsUi.view")
          ) : hit.kind === "favorites" || hit.kind === "moments" ? (
            t("omniSearch.open")
          ) : (
            <>
              <Icon name="chat" />
              {t("contactsUi.message")}
            </>
          )}
        </span>
      )}
    </Command.Item>
  );
}
