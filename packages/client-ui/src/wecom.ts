import type { PeerClassification, PeerOpenIm, PeerOpenImAction } from "@agent-wechat/shared";

/** Whether a WeChat username identifies a WeCom (`@openim`) person or customer service contact. */
export function isWeComContactId(id: string | null | undefined): boolean {
  return !!id && (id.endsWith("@openim") || id.endsWith("@kefu.openim"));
}

/** Whether a group ID identifies a WeCom (`@im.chatroom`) group. */
export function isWeComGroupId(id: string | null | undefined): boolean {
  return !!id && id.endsWith("@im.chatroom");
}

/** Whether a contact or group member is a WeCom contact. */
export function isWeComContact(contact: { id?: string | null; classification?: PeerClassification | null } | null | undefined): boolean {
  if (!contact) return false;
  const category = contact.classification?.category;
  if (category === "openim" || category === "openim_customer_service") return true;
  return isWeComContactId(contact.id);
}

/**
 * WeChat's OpenIM wording language number (matching `wechat_protocol::openim::language_id`):
 * 1 = Simplified Chinese (`zh_CN`), 2 = Traditional Chinese (`zh_TW`), 3 = other languages.
 */
export function preferredOpenImLangId(locale: string | null | undefined): number {
  const normalized = (locale ?? "").toLowerCase().replace("_", "-");
  if (normalized.startsWith("zh-tw") || normalized.startsWith("zh-hk") || normalized.startsWith("zh-mo") || normalized.startsWith("zh-hant")) {
    return 2;
  }
  if (normalized.startsWith("zh")) return 1;
  return 3;
}

/**
 * Localized WeCom company name from `classification.openIm.wordings`, falling back to
 * Simplified Chinese (what the daemon fetches by default), then the first non-empty
 * wording, and finally the localized "WeCom" fallback when none is saved yet.
 */
export function weComCompanyName(openIm: PeerOpenIm | null | undefined, locale: string | null | undefined, fallback: string): string {
  const wordings = (openIm?.wordings ?? []).filter((entry) => entry.text.trim().length > 0);
  if (wordings.length === 0) return fallback;
  const preferred = preferredOpenImLangId(locale);
  const exact = wordings.find((entry) => entry.languageId === preferred);
  if (exact) return exact.text.trim();
  const simplified = wordings.find((entry) => entry.languageId === 1);
  if (simplified) return simplified.text.trim();
  return wordings[0].text.trim();
}

const SAFE_TEL_PATTERN = /^[+\d][\d\s().-]{0,31}$/;
const SAFE_EMAIL_PATTERN = /^[^\s\u0000-\u001f\u007f@]+@[^\s\u0000-\u001f\u007f@]+$/;

/**
 * Validate a WeCom custom-info action into a safe link target (`http:`, `https:`, `tel:`, `mailto:`).
 * Returns `null` for unsupported, malformed, or unsafe schemes.
 */
export function safeOpenImActionHref(action: PeerOpenImAction | null | undefined): { href: string; external: boolean } | null {
  if (!action) return null;
  if (action.url) {
    try {
      const parsed = new URL(action.url.trim());
      if (parsed.protocol === "https:" || parsed.protocol === "http:") {
        return { href: parsed.href, external: true };
      }
    } catch {
      /* Ignore malformed URLs. */
    }
  }
  if (action.mailTo) {
    const address = action.mailTo.trim();
    if (SAFE_EMAIL_PATTERN.test(address)) {
      return { href: `mailto:${address}`, external: false };
    }
  }
  if (action.tel) {
    const raw = action.tel.trim();
    if (SAFE_TEL_PATTERN.test(raw)) {
      const normalized = raw.replace(/[^\d+]/g, "");
      if (normalized.length > 0) return { href: `tel:${normalized}`, external: false };
    }
  }
  return null;
}
