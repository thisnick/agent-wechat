import type { OwnTextStatus, SetOwnTextStatusInput, TextStatusVisibility } from "@agent-wechat/shared";
import type { ChannelAgentTool } from "openclaw/plugin-sdk/channel-contract";
import type { OpenClawPluginApi, OpenClawPluginToolContext } from "openclaw/plugin-sdk/core";
import { ensureNativeHost } from "./native-host.ts";
import { createOwnerSessionGate, type OwnerRouteResolver, type OwnerSessionReader } from "./owner-session-guard.ts";

const TOOL_NAME = "wechat_text_status";
const CUSTOM_ICON_ID = "userdefine";
const MAX_TEXT_UNITS = 2000;
const MAX_CUSTOM_LABEL_UNITS = 32;
const MAX_AUDIENCE = 1000;
type TextStatusAction = "get" | "icons" | "set" | "clear";
const CHANGE_ACTIONS: ReadonlySet<TextStatusAction> = new Set(["set", "clear"]);
const ALLOWED_FIELDS: Record<TextStatusAction, readonly string[]> = {
  get: [],
  icons: [],
  clear: [],
  set: ["iconId", "iconLabel", "text", "visibility", "contactIds", "labelIds", "idempotencyKey"],
};
const CONTROL_OR_SPACE_RE = /[\s\u0000-\u001f\u007f-\u009f]/u;

function isAction(value: unknown): value is TextStatusAction {
  return typeof value === "string" && Object.hasOwn(ALLOWED_FIELDS, value);
}

function halfWidthUnits(value: string): number {
  let units = 0;
  for (const ch of value) units += (ch.codePointAt(0) ?? 0) > 127 ? 2 : 1;
  return units;
}

function hasDisallowedControl(value: string, allowNewlineTab: boolean): boolean {
  for (const ch of value) {
    const code = ch.codePointAt(0) ?? 0;
    const isControl = code < 0x20 || (code >= 0x7f && code <= 0x9f);
    if (!isControl) continue;
    if (allowNewlineTab && (code === 0x09 || code === 0x0a || code === 0x0d)) continue;
    return true;
  }
  return false;
}

function describeTextStatusAudience(visibility: TextStatusVisibility): string {
  switch (visibility.kind) {
    case "everyone":
      return "Everyone (all contacts allowed by your privacy settings)";
    case "only_me":
      return "Only me";
    case "visible_to":
    case "hidden_from": {
      const parts: string[] = [];
      if (visibility.users.length > 0) parts.push(`contacts: ${visibility.users.join(", ")}`);
      if (visibility.labelIds.length > 0) parts.push(`labels: ${visibility.labelIds.join(", ")}`);
      const target = parts.length > 0 ? parts.join("; ") : "none";
      return visibility.kind === "visible_to" ? `Only ${target}` : `Everyone except ${target}`;
    }
  }
}

function parseAudienceList(rawUsers: unknown, rawLabels: unknown): { users: string[]; labelIds: number[] } {
  let users: string[] = [];
  if (rawUsers !== undefined) {
    if (!Array.isArray(rawUsers) || rawUsers.length > MAX_AUDIENCE) throw Error("Invalid contactIds");
    const seen = new Set<string>();
    for (const item of rawUsers) {
      if (
        typeof item !== "string" ||
        !item ||
        item.trim() !== item ||
        Buffer.byteLength(item, "utf8") > 256 ||
        CONTROL_OR_SPACE_RE.test(item) ||
        seen.has(item)
      ) {
        throw Error("Invalid contactIds");
      }
      seen.add(item);
    }
    users = [...rawUsers];
  }
  let labelIds: number[] = [];
  if (rawLabels !== undefined) {
    if (!Array.isArray(rawLabels) || rawLabels.length > MAX_AUDIENCE) throw Error("Invalid labelIds");
    const seen = new Set<number>();
    for (const item of rawLabels) {
      if (typeof item !== "number" || !Number.isInteger(item) || item < 1 || item > 0xffffffff || seen.has(item)) {
        throw Error("Invalid labelIds");
      }
      seen.add(item);
    }
    labelIds = [...rawLabels];
  }
  return { users, labelIds };
}

function parseSetArgs(args: Record<string, unknown>): { input: SetOwnTextStatusInput; idempotencyKey: string } {
  const iconId = args.iconId;
  if (typeof iconId !== "string" || !iconId || iconId.trim() !== iconId || Buffer.byteLength(iconId, "utf8") > 64 || CONTROL_OR_SPACE_RE.test(iconId)) {
    throw Error("Invalid iconId");
  }
  let iconLabel: string | undefined;
  if (args.iconLabel !== undefined) {
    if (typeof args.iconLabel !== "string") throw Error("Invalid iconLabel");
    const trimmed = args.iconLabel.trim();
    if (!trimmed || Buffer.byteLength(trimmed, "utf8") > 128 || hasDisallowedControl(trimmed, false)) throw Error("Invalid iconLabel");
    if (iconId === CUSTOM_ICON_ID && halfWidthUnits(trimmed) > MAX_CUSTOM_LABEL_UNITS) throw Error("Custom iconLabel exceeds 32 half-width units");
    iconLabel = trimmed;
  } else if (iconId === CUSTOM_ICON_ID) {
    throw Error("iconLabel is required when iconId is userdefine");
  }
  let text = "";
  if (args.text !== undefined) {
    if (typeof args.text !== "string" || hasDisallowedControl(args.text, true) || halfWidthUnits(args.text) > MAX_TEXT_UNITS) {
      throw Error("Invalid status text");
    }
    text = args.text;
  }
  const key = args.idempotencyKey;
  if (typeof key !== "string" || !key.trim() || key.trim() !== key || key.length > 200 || !/^[\x20-\x7e]+$/u.test(key)) {
    throw Error("Missing or invalid idempotencyKey");
  }
  const visKind = args.visibility;
  if (visKind !== "everyone" && visKind !== "only_me" && visKind !== "visible_to" && visKind !== "hidden_from") {
    throw Error("Explicit visibility is required: everyone, only_me, visible_to, or hidden_from");
  }
  if ((visKind === "everyone" || visKind === "only_me") && (args.contactIds !== undefined || args.labelIds !== undefined)) {
    throw Error(`contactIds and labelIds are not allowed when visibility is ${visKind}`);
  }
  const { users, labelIds } = parseAudienceList(args.contactIds, args.labelIds);
  let visibility: TextStatusVisibility;
  if (visKind === "everyone" || visKind === "only_me") {
    visibility = { kind: visKind };
  } else {
    if (users.length === 0 && labelIds.length === 0) throw Error(`Provide at least one contactId or labelId when visibility is ${visKind}`);
    visibility = { kind: visKind, users, labelIds };
  }
  return {
    input: { iconId, ...(iconLabel ? { iconLabel } : {}), text, visibility },
    idempotencyKey: key,
  };
}

function statusResponse(accountId: string, status: OwnTextStatus | null) {
  return {
    accountId,
    status,
    visibleTo: status ? describeTextStatusAudience(status.visibility) : null,
  };
}

/** Optional owner-only tool for viewing, setting, clearing, and listing icons for the account's own 24-hour text status. */
export function createNativeTextStatusTools(
  context: OpenClawPluginToolContext,
  dependencies: { host?: typeof ensureNativeHost; sessions?: OwnerSessionReader; routing?: OwnerRouteResolver } = {},
): ChannelAgentTool[] {
  const gate = createOwnerSessionGate(context, {
    sessions: dependencies.sessions,
    routing: dependencies.routing,
    afterChangeHint:
      "Check the active status with action get before retrying; reuse the previous idempotencyKey only for a timed-out set, or use a new key if set returned text_status_uncertain and get shows nothing is live.",
  });
  if (!gate) return [];
  const { accountId, guard, ownerSessionCurrent } = gate;

  return [
    {
      name: TOOL_NAME,
      label: "WeChat Text Status",
      description:
        "View, set, clear, or list active icons for your own 24-hour WeChat personal text status. Optional and owner-only in a private owner session. Status reads are live from WeChat; an encrypted publish receipt is kept for 7 days to prevent duplicate posts. Setting a status requires an explicit visibility (everyone, only_me, visible_to, or hidden_from) and a fresh idempotencyKey for each new status; always tell the owner who can see the status. After a timed-out or text_status_uncertain set, check with action get first; if set returned text_status_uncertain and get shows the status isn't live, use a new key. Clearing ends any active status and takes no key.",
      parameters: {
        type: "object",
        additionalProperties: false,
        required: ["action"],
        properties: {
          action: {
            type: "string",
            enum: ["get", "icons", "set", "clear"],
            description: "Exact text-status action: get current active status, list active icons, set/replace status, or clear active status.",
          },
          iconId: {
            type: "string",
            minLength: 1,
            maxLength: 64,
            description: "Active status icon ID from action icons (for example 1011 or userdefine). Required for set.",
          },
          iconLabel: {
            type: "string",
            minLength: 1,
            maxLength: 128,
            description: "Display label for the icon. Required (up to 32 half-width units) when iconId is userdefine; optional otherwise.",
          },
          text: {
            type: "string",
            maxLength: 2000,
            description: "Optional status text up to 2000 half-width units (ASCII counts as 1, non-ASCII as 2). Omit or leave empty for an icon-only status.",
          },
          visibility: {
            type: "string",
            enum: ["everyone", "only_me", "visible_to", "hidden_from"],
            description: "Required explicit audience for set: everyone, only_me, visible_to (allow-list), or hidden_from (block-list). Never omitted.",
          },
          contactIds: {
            type: "array",
            maxItems: MAX_AUDIENCE,
            uniqueItems: true,
            items: { type: "string", minLength: 1, maxLength: 256 },
            description: "Distinct contact WeChat IDs for visible_to or hidden_from. Omit for everyone or only_me.",
          },
          labelIds: {
            type: "array",
            maxItems: MAX_AUDIENCE,
            uniqueItems: true,
            items: { type: "integer", minimum: 1, maximum: 4294967295 },
            description: "Distinct contact label IDs for visible_to or hidden_from. Omit for everyone or only_me.",
          },
          idempotencyKey: {
            type: "string",
            minLength: 1,
            maxLength: 200,
            description:
              "Required non-blank ASCII key for set. Use a new key for each new status, including posting the same one again after it was cleared or expired; reuse a key only when retrying a timed-out set, and if set returned text_status_uncertain and get shows the status isn't live, use a new key.",
          },
        },
      } as ChannelAgentTool["parameters"],
      execute: async (_callId: string, rawInput: unknown, signal?: AbortSignal) => {
        if (!rawInput || typeof rawInput !== "object" || Array.isArray(rawInput)) throw Error("Invalid text-status tool input");
        const args = rawInput as Record<string, unknown>;
        const action = args.action;
        if (!isAction(action) || Object.keys(args).some((k) => k !== "action" && !ALLOWED_FIELDS[action].includes(k))) {
          throw Error("Invalid text-status tool action or fields");
        }
        const parsedSet = action === "set" ? parseSetArgs(args) : null;
        guard(signal);
        await ownerSessionCurrent(false);
        const native = guard(signal);
        const { client } = await (dependencies.host ?? ensureNativeHost)(native);
        guard(signal);
        await ownerSessionCurrent(false);
        guard(signal);

        let details: Record<string, unknown>;
        switch (action) {
          case "get": {
            const view = await client.ownTextStatus(accountId, signal);
            details = statusResponse(accountId, view.status);
            break;
          }
          case "icons": {
            const catalog = await client.textStatusIcons(accountId, signal);
            details = { accountId, groups: catalog.groups };
            break;
          }
          case "set": {
            if (!parsedSet) throw Error("Invalid text-status set input");
            const created = await client.setOwnTextStatus(accountId, parsedSet.input, parsedSet.idempotencyKey, signal);
            details = statusResponse(accountId, created);
            break;
          }
          case "clear": {
            const cleared = await client.clearOwnTextStatus(accountId, signal);
            details = { accountId, cleared: cleared.cleared, clearedStatusId: cleared.clearedStatusId };
            break;
          }
        }

        guard(signal);
        await ownerSessionCurrent(CHANGE_ACTIONS.has(action));
        guard(signal);
        return { content: [{ type: "text" as const, text: JSON.stringify(details) }], details };
      },
    },
  ];
}

/** Registers the optional owner-only `wechat_text_status` tool with OpenClaw. */
export function registerNativeTextStatusTool(api: OpenClawPluginApi): void {
  api.registerTool(
    {
      contextVersion: 2,
      create: (context) =>
        createNativeTextStatusTools(context, {
          sessions: api.runtime?.agent?.session,
          routing: api.runtime?.channel?.routing,
        }),
    },
    { names: [TOOL_NAME], optional: true },
  );
}
