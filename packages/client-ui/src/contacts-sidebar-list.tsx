import { useMemo, useState } from "react";
import { Star, Tag } from "lucide-react";
import { isClawBotChat, type NativeContact } from "@agent-wechat/shared";
import type { Connection } from "./connection.ts";
import type { RequestSelection } from "./contact-requests.tsx";
import { HubAvatar } from "./avatars.tsx";
import { currentLanguage, t } from "./i18n.ts";
import { router } from "./router.ts";
import type { ViewRoute } from "./routes.ts";
import { Icon } from "./ui.tsx";
import { isWeComContact, weComCompanyName } from "./wecom.ts";

export type ContactSidebarFilter = "all" | "starred" | "wecom" | "blocked";

function ContactRow({
  connection,
  account,
  contact,
  select,
  setRequestSelection,
}: {
  connection: Connection;
  account: string;
  contact: NativeContact;
  select: (id: string) => void;
  setRequestSelection: (selection: RequestSelection) => void;
}) {
  const displayName = contact.displayName || contact.id;
  const wecom = isWeComContact(contact);
  const company = wecom ? weComCompanyName(contact.classification?.openIm, currentLanguage(), t("contactsUi.wecomFallback")) : null;
  const secondary = contact.remark && contact.nickname && contact.remark !== contact.nickname ? contact.nickname : contact.alias || contact.username;

  return (
    <div className="contact-list-row">
      <button type="button" className="chat-row contact-list-main" onClick={() => select(contact.id)}>
        <HubAvatar connection={connection} account={account} username={contact.id} name={displayName} />
        <div className="chat-copy">
          <div className="contact-row-title">
            <strong>{displayName}</strong>
            {contact.starred && <Star size={12} fill="currentColor" className="contact-row-star" aria-hidden="true" />}
            {company && <span className="wecom-company">@{company}</span>}
            {contact.blocked && <span className="contact-blocked-badge">{t("contactsUi.blockedBadge")}</span>}
          </div>
          <p className="preview">{secondary}</p>
        </div>
      </button>
      {!isClawBotChat(contact.id) && (
        <button
          type="button"
          className="contact-list-details icon-btn"
          aria-label={t("contactsUi.detailsFor", { name: displayName })}
          onClick={() => setRequestSelection({ contact: { id: contact.id, displayName } })}
        >
          <Icon name="panel" />
        </button>
      )}
    </div>
  );
}

/**
 * Contacts sidebar content: Friend Requests + Labels utility rows, quiet filter chips
 * (`All | Starred | WeCom | Blocked`), and the friend list grouped with Starred at top.
 */
export function ContactsSidebarList({
  connection,
  account,
  here,
  activeView,
  contacts,
  loading,
  query,
  requestsCount,
  labelsCount,
  select,
  setRequestSelection,
}: {
  connection: Connection;
  account: string;
  here: { server: string; account: string };
  activeView: ViewRoute["name"];
  contacts: NativeContact[];
  loading: boolean;
  query: string;
  requestsCount: number;
  labelsCount: number;
  select: (id: string) => void;
  setRequestSelection: (selection: RequestSelection) => void;
}) {
  const [filter, setFilter] = useState<ContactSidebarFilter>("all");

  const friends = useMemo(() => contacts.filter((c) => c.relation === "friend"), [contacts]);
  const blockedCount = useMemo(() => friends.filter((c) => c.blocked === true).length, [friends]);
  const activeFilter: ContactSidebarFilter = filter === "blocked" && blockedCount === 0 ? "all" : filter;

  const filtered = useMemo(() => {
    const q = query.trim().toLowerCase();
    return friends.filter((c) => {
      if (activeFilter === "starred" && c.starred !== true) return false;
      if (activeFilter === "wecom" && !isWeComContact(c)) return false;
      if (activeFilter === "blocked" && c.blocked !== true) return false;
      if (!q) return true;
      return [c.displayName, c.nickname, c.remark, c.alias, c.username, c.id].some((v) => v?.toLowerCase().includes(q));
    });
  }, [friends, activeFilter, query]);

  const starredGroup = useMemo(() => (activeFilter === "all" ? filtered.filter((c) => c.starred === true) : []), [filtered, activeFilter]);
  const restGroup = useMemo(() => (activeFilter === "all" ? filtered.filter((c) => c.starred !== true) : filtered), [filtered, activeFilter]);

  const chips: { key: ContactSidebarFilter; label: string }[] = [
    { key: "all", label: t("contactsUi.filterAll") },
    { key: "starred", label: t("contactsUi.filterStarred") },
    { key: "wecom", label: t("contactsUi.filterWecom") },
    ...(blockedCount > 0 ? [{ key: "blocked" as const, label: t("contactsUi.filterBlocked") }] : []),
  ];

  return (
    <>
      <div className="contacts-utility-links">
        <button
          type="button"
          className={`friend-request-link${activeView === "friend-requests" ? " is-active" : ""}`}
          onClick={() => router.push({ name: "friend-requests", ...here })}
        >
          <span>{t("contactsUi.requests")}</span>
          {requestsCount > 0 && <span className="contact-request-badge">{requestsCount}</span>}
        </button>
        <button
          type="button"
          className={`friend-request-link${activeView === "contact-labels" ? " is-active" : ""}`}
          onClick={() => router.push({ name: "contact-labels", ...here })}
        >
          <span className="contacts-utility-label">
            <Tag size={14} strokeWidth={1.8} aria-hidden="true" />
            <span>{t("contactsUi.labelsTitle")}</span>
          </span>
          {labelsCount > 0 && <span className="contacts-utility-count">{labelsCount}</span>}
        </button>
      </div>

      <fieldset className="contacts-filter-bar" aria-label={t("contactsUi.filterContacts")}>
        {chips.map((chip) => (
          <button key={chip.key} type="button" className="contacts-filter-chip" aria-pressed={activeFilter === chip.key} onClick={() => setFilter(chip.key)}>
            {chip.label}
          </button>
        ))}
      </fieldset>

      <div className="chat-list">
        {starredGroup.length > 0 && (
          <>
            <div className="contacts-group-heading">{t("contactsUi.starredGroup")}</div>
            {starredGroup.map((contact) => (
              <ContactRow
                key={contact.id}
                connection={connection}
                account={account}
                contact={contact}
                select={select}
                setRequestSelection={setRequestSelection}
              />
            ))}
            {restGroup.length > 0 && <div className="contacts-group-heading">{t("contactsUi.allContactsGroup")}</div>}
          </>
        )}
        {restGroup.map((contact) => (
          <ContactRow key={contact.id} connection={connection} account={account} contact={contact} select={select} setRequestSelection={setRequestSelection} />
        ))}
        {!loading && filtered.length === 0 && (
          <p className="no-results">
            {query ? t("main.noMatches") : activeFilter !== "all" ? t("contactsUi.noFilteredContacts") : t("main.noConversationsYet")}
          </p>
        )}
      </div>
    </>
  );
}
