import { ExternalLink } from "lucide-react";
import type { ContactSourceKind, NativeContact } from "@agent-wechat/shared";
import { emojiText } from "./emoji-text.ts";
import { formatLocale, t } from "./i18n.ts";
import { formatContactAddedDate, formatContactRegion } from "./contact-label-helpers.ts";
import { safeOpenImActionHref } from "./wecom.ts";

function contactSourceLabel(kind: ContactSourceKind | null | undefined): string | null {
  switch (kind) {
    case "qq_id":
      return t("contactsUi.sourceQqId");
    case "wechat_id_search":
      return t("contactsUi.sourceWechatIdSearch");
    case "friend_verification":
      return t("contactsUi.sourceFriendVerification");
    case "phone_contacts":
      return t("contactsUi.sourcePhoneContacts");
    case "group_chat":
      return t("contactsUi.sourceGroupChat");
    case "phone_number_search":
      return t("contactsUi.sourcePhoneNumberSearch");
    case "contact_card":
      return t("contactsUi.sourceContactCard");
    case "people_nearby":
      return t("contactsUi.sourcePeopleNearby");
    case "qr_code":
      return t("contactsUi.sourceQrCode");
    case "facebook":
      return t("contactsUi.sourceFacebook");
    default:
      return null;
  }
}

type MetaRow = {
  key: string;
  label: string;
  value: string;
  href?: string;
  external?: boolean;
};

/**
 * Saved contact profile metadata (`#1071` fields plus WeCom custom info and Channels).
 * Omits null/empty fields cleanly and renders nothing when no metadata is saved.
 */
export function ContactProfileSection({ contact }: { contact: NativeContact | undefined }) {
  if (!contact) return null;

  const rows: MetaRow[] = [];
  const signature = contact.signature?.trim();
  if (signature) {
    rows.push({ key: "signature", label: t("contactsUi.whatsUp"), value: emojiText(signature) });
  }
  const region = formatContactRegion(contact.region);
  if (region) {
    rows.push({ key: "region", label: t("contactsUi.region"), value: region });
  }
  if (contact.gender === "female" || contact.gender === "male") {
    rows.push({
      key: "gender",
      label: t("contactsUi.gender"),
      value: t(contact.gender === "female" ? "contactsUi.genderFemale" : "contactsUi.genderMale"),
    });
  }
  const sourceLabel = contactSourceLabel(contact.source?.kind);
  if (sourceLabel) {
    rows.push({ key: "source", label: t("contactsUi.source"), value: sourceLabel });
  }
  const added = formatContactAddedDate(contact.addedAt, formatLocale());
  if (added) {
    rows.push({ key: "added", label: t("contactsUi.added"), value: added });
  }

  const openIm = contact.classification?.openIm;
  if (openIm?.customInfo?.length) {
    for (let i = 0; i < openIm.customInfo.length; i++) {
      const line = openIm.customInfo[i];
      const title = line.title.trim();
      const text = line.text.trim();
      if (!title || !text) continue;
      const safe = safeOpenImActionHref(line.action);
      rows.push({
        key: `openim-${i}-${title}`,
        label: title,
        value: text,
        href: safe?.href,
        external: safe?.external,
      });
    }
  }
  const channels = openIm?.channelsUsername?.trim();
  if (channels) {
    rows.push({ key: "channels", label: t("contactsUi.channels"), value: channels });
  }

  if (rows.length === 0) return null;

  return (
    <dl className="contact-profile-meta">
      {rows.map((row) => (
        <div className="contact-profile-meta-row" key={row.key}>
          <dt>{row.label}</dt>
          <dd>
            {row.href ? (
              <a
                className="contact-profile-link"
                href={row.href}
                target={row.external ? "_blank" : undefined}
                rel={row.external ? "noopener noreferrer" : undefined}
              >
                <span>{row.value}</span>
                {row.external && <ExternalLink size={12} strokeWidth={1.9} aria-hidden="true" />}
              </a>
            ) : (
              row.value
            )}
          </dd>
        </div>
      ))}
    </dl>
  );
}
