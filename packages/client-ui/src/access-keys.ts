import type { NativeAccessToken, TokenScope } from "@agent-wechat/shared";
import { formatLocale, t } from "./i18n.ts";
import type { Account } from "./session.ts";

export const ALL_TOKEN_SCOPES: readonly TokenScope[] = ["read", "media", "send", "read-state", "login", "calls", "admin"];

export type AccessKeyPresetId = "read" | "read-media" | "agent" | "calls";

export const ACCESS_KEY_PRESETS: readonly { id: AccessKeyPresetId; scopes: readonly TokenScope[] }[] = [
  { id: "read", scopes: ["read"] },
  { id: "read-media", scopes: ["read", "media"] },
  { id: "agent", scopes: ["read", "media", "send", "read-state", "login"] },
  { id: "calls", scopes: ["calls"] },
];

export type AccessKeyExpiryOption = "never" | "7d" | "30d" | "90d" | "1y" | "custom";

export type AccessKeyStatus = "active" | "expiring_soon" | "expired" | "revoked";

const EXPIRING_SOON_WINDOW_SECS = 14 * 24 * 60 * 60;

export function classifyTokenStatus(token: Pick<NativeAccessToken, "revoked" | "expiresAt">, nowSec = Math.floor(Date.now() / 1000)): AccessKeyStatus {
  if (token.revoked) return "revoked";
  if (token.expiresAt !== null && token.expiresAt <= nowSec) return "expired";
  if (token.expiresAt !== null && token.expiresAt - nowSec <= EXPIRING_SOON_WINDOW_SECS) return "expiring_soon";
  return "active";
}

export function isTokenActive(token: Pick<NativeAccessToken, "revoked" | "expiresAt">, nowSec = Math.floor(Date.now() / 1000)): boolean {
  const status = classifyTokenStatus(token, nowSec);
  return status === "active" || status === "expiring_soon";
}

export function matchingPreset(scopes: readonly TokenScope[]): AccessKeyPresetId | "custom" {
  const key = [...new Set(scopes)].sort().join(",");
  for (const preset of ACCESS_KEY_PRESETS) {
    if ([...preset.scopes].sort().join(",") === key) return preset.id;
  }
  return "custom";
}

export function orderScopes(scopes: readonly TokenScope[]): TokenScope[] {
  const set = new Set(scopes);
  return ALL_TOKEN_SCOPES.filter((scope) => set.has(scope));
}

export function slugifyTokenName(name: string): string {
  const slug = name
    .trim()
    .toLowerCase()
    .replace(/[^a-z0-9]+/g, "-")
    .replace(/^-+|-+$/g, "")
    .slice(0, 32);
  return slug || "access-key";
}

export function tokenFileName(name: string): string {
  return `agent-wechat-${slugifyTokenName(name)}.token`;
}

export function maskTokenSecret(secret: string, prefix?: string): string {
  const visible = prefix ?? secret.slice(0, Math.min(12, secret.length));
  return `${visible}${"•".repeat(32)}`;
}

export function computeExpiresAt(
  option: AccessKeyExpiryOption,
  customDate: string,
  nowSec = Math.floor(Date.now() / 1000),
): { expiresAt?: number; error?: string } {
  const DAY = 24 * 60 * 60;
  switch (option) {
    case "never":
      return {};
    case "7d":
      return { expiresAt: nowSec + 7 * DAY };
    case "30d":
      return { expiresAt: nowSec + 30 * DAY };
    case "90d":
      return { expiresAt: nowSec + 90 * DAY };
    case "1y":
      return { expiresAt: nowSec + 365 * DAY };
    case "custom": {
      if (!/^\d{4}-\d{2}-\d{2}$/.test(customDate)) {
        return { error: t("accessKeys.validationExpiryFuture") };
      }
      const [year, month, day] = customDate.split("-").map(Number);
      // Local end-of-day on the selected calendar date.
      const endOfDayMs = new Date(year, month - 1, day, 23, 59, 59, 0).getTime();
      if (!Number.isFinite(endOfDayMs)) {
        return { error: t("accessKeys.validationExpiryFuture") };
      }
      const ts = Math.floor(endOfDayMs / 1000);
      if (ts <= nowSec) {
        return { error: t("accessKeys.validationExpiryFuture") };
      }
      return { expiresAt: ts };
    }
  }
}

export function defaultCustomExpiryDate(nowMs = Date.now()): string {
  const target = new Date(nowMs + 90 * 24 * 60 * 60 * 1000);
  const year = target.getFullYear();
  const month = String(target.getMonth() + 1).padStart(2, "0");
  const day = String(target.getDate()).padStart(2, "0");
  return `${year}-${month}-${day}`;
}

export function formatTokenDate(unixSec: number | null | undefined): string {
  if (unixSec == null) return "";
  try {
    return new Intl.DateTimeFormat(formatLocale(), { dateStyle: "medium" }).format(new Date(unixSec * 1000));
  } catch {
    return new Date(unixSec * 1000).toISOString().slice(0, 10);
  }
}

export function formatTokenLastUsed(unixSec: number | null | undefined, nowSec = Math.floor(Date.now() / 1000)): string {
  if (unixSec == null) return t("accessKeys.neverUsed");
  const diff = Math.max(0, nowSec - unixSec);
  if (diff < 60) return t("accessKeys.justNow");
  if (diff < 3600) return t("accessKeys.minutesAgo", { count: Math.floor(diff / 60) });
  if (diff < 86400) return t("accessKeys.hoursAgo", { count: Math.floor(diff / 3600) });
  return formatTokenDate(unixSec);
}

export function describeTokenAccounts(accountIds: readonly string[], accounts: readonly Account[]): string {
  if (accountIds.includes("*")) return t("accessKeys.allAccountsBadge");
  return accountIds
    .map((id) => {
      const matched = accounts.find((account) => account.id === id);
      return matched ? matched.alias || matched.id : t("accessKeys.removedAccount", { id });
    })
    .join(", ");
}

function exampleAccountId(grantAccounts: readonly string[], availableAccounts: readonly Account[]): string {
  if (!grantAccounts.includes("*") && grantAccounts[0]) return grantAccounts[0];
  return availableAccounts[0]?.id ?? "ACCOUNT_ID";
}

function shellQuote(value: string): string {
  if (/^[A-Za-z0-9_./:@+-]+$/.test(value)) return value;
  return `'${value.replace(/'/g, "'\\''")}'`;
}

/** Ready-to-run wx CLI setup snippet using `--token-file` (never raw secrets in argv). */
export function buildCliSnippet(
  endpoint: string,
  name: string,
  grantAccounts: readonly string[],
  scopes: readonly TokenScope[],
  availableAccounts: readonly Account[],
): string {
  const serverName = slugifyTokenName(name);
  const file = tokenFileName(name);
  const account = exampleAccountId(grantAccounts, availableAccounts);
  const hasRead = scopes.includes("read") || scopes.includes("admin");
  const hasCalls = scopes.includes("calls");
  const lines = [`wx config servers add ${shellQuote(serverName)} \\`, `  --url ${shellQuote(endpoint)} \\`, `  --token-file /path/to/${file}`];
  if (hasRead) {
    lines.push(`wx --server-name ${shellQuote(serverName)} events watch --account ${shellQuote(account)} --json --cursor-file ./cursor.txt`);
  } else if (hasCalls) {
    lines.push(`wx --server-name ${shellQuote(serverName)} calls status --account ${shellQuote(account)}`);
  }
  return lines.join("\n");
}

/** Ready-to-run curl snippet passing the bearer header via stdin config (never in URLs or curl argv). */
export function buildCurlSnippet(
  endpoint: string,
  name: string,
  grantAccounts: readonly string[],
  scopes: readonly TokenScope[],
  availableAccounts: readonly Account[],
): string {
  const file = tokenFileName(name);
  const account = exampleAccountId(grantAccounts, availableAccounts);
  const base = endpoint.replace(/\/+$/, "");
  const hasRead = scopes.includes("read") || scopes.includes("admin");
  const hasCalls = scopes.includes("calls");
  if (hasRead) {
    return [
      `printf 'header = "Authorization: Bearer %s"\\n' "$(cat /path/to/${file})" | \\`,
      `  curl -K - "${base}/v1/accounts/${encodeURIComponent(account)}/events/stream?newest=true"`,
    ].join("\n");
  }
  if (hasCalls) {
    return [
      `printf 'header = "Authorization: Bearer %s"\\n' "$(cat /path/to/${file})" | \\`,
      `  curl -K - "${base}/v1/accounts/${encodeURIComponent(account)}/calls/current"`,
    ].join("\n");
  }
  return [
    "# Replace <endpoint> with a route allowed by this key's scopes",
    `printf 'header = "Authorization: Bearer %s"\\n' "$(cat /path/to/${file})" | \\`,
    `  curl -K - "${base}/v1/accounts/${encodeURIComponent(account)}/<endpoint>"`,
  ].join("\n");
}

export function validateTokenNameInput(raw: string): string | null {
  const trimmed = raw.trim();
  if (!trimmed) return t("accessKeys.validationNameRequired");
  const bytes = new TextEncoder().encode(trimmed).length;
  if (bytes > 128) return t("accessKeys.validationNameTooLong");
  for (let i = 0; i < trimmed.length; i++) {
    const code = trimmed.charCodeAt(i);
    if (code < 0x20 || code === 0x7f) return t("accessKeys.validationNameInvalid");
  }
  return null;
}
