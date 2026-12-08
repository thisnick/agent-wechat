import { invoke } from "@tauri-apps/api/core";
import type { WebA8KeyResolution } from "@agent-wechat/shared";
import type { Connection } from "./connection.ts";
import { desktop } from "./desktop.ts";
import { sharedLinkTarget } from "./shared-link-target.ts";

export interface WeChatWebViewerState {
  open: boolean;
  loading: boolean;
  url: string;
  originalUrl: string;
  host: string;
  title: string;
  authenticated: boolean;
  error: string | null;
}

const INITIAL_STATE: WeChatWebViewerState = {
  open: false,
  loading: false,
  url: "",
  originalUrl: "",
  host: "",
  title: "",
  authenticated: false,
  error: null,
};

let currentState: WeChatWebViewerState = INITIAL_STATE;
let requestSerial = 0;
const listeners = new Set<() => void>();

function emit(next: WeChatWebViewerState) {
  currentState = next;
  for (const listener of listeners) listener();
}

export function subscribeWeChatWebViewer(listener: () => void): () => void {
  listeners.add(listener);
  return () => listeners.delete(listener);
}

export function getWeChatWebViewerSnapshot(): WeChatWebViewerState {
  return currentState;
}

export function closeWeChatWebViewer(): void {
  requestSerial += 1;
  emit(INITIAL_STATE);
}

export interface OpenWeChatWebLinkDeps {
  isDesktop?: boolean;
  openNativeWebview?: (payload: { url: string; title?: string; userAgent?: string }) => Promise<void>;
  resolveA8Key?: (accountId: string, url: string) => Promise<WebA8KeyResolution>;
}

/**
 * Resolve an HTTP(S) link with `geta8key` when an account is active, then open it
 * in the native Tauri WeChat WebView (desktop) or the in-app WebViewer dialog (browser).
 */
export async function openWeChatWebLink(
  connection: Connection | null | undefined,
  accountId: string | null | undefined,
  rawUrl: string,
  title?: string | null,
  deps: OpenWeChatWebLinkDeps = {},
): Promise<boolean> {
  const target = sharedLinkTarget(rawUrl);
  if (!target) return false;

  const serial = ++requestSerial;
  const isDesktop = deps.isDesktop ?? desktop;
  const displayTitle = title?.trim() || target.host;
  const resolveFn =
    deps.resolveA8Key ??
    (connection && accountId ? (acct: string, url: string) => connection.resolveWebA8Key(acct, url) : null);

  if (!isDesktop) {
    emit({
      open: true,
      loading: Boolean(resolveFn && accountId),
      url: target.href,
      originalUrl: target.href,
      host: target.host,
      title: displayTitle,
      authenticated: false,
      error: null,
    });
  }

  let resolvedUrl = target.href;
  let userAgent: string | undefined;
  let authenticated = false;
  let resolvedTitle = displayTitle;
  let resolutionError: string | null = null;

  if (resolveFn && accountId) {
    try {
      const result = await resolveFn(accountId, target.href);
      const checked = sharedLinkTarget(result.resolvedUrl);
      if (checked) {
        resolvedUrl = checked.href;
      }
      userAgent = result.userAgent;
      authenticated = result.authenticated;
      if (result.title?.trim()) {
        resolvedTitle = result.title.trim();
      }
    } catch (error) {
      resolutionError = error instanceof Error ? error.message : String(error);
    }
  }

  if (serial !== requestSerial) return true;

  if (isDesktop) {
    const openNative =
      deps.openNativeWebview ??
      ((payload) => invoke<void>("desktop_open_wechat_webview", { request: payload }));
    try {
      await openNative({
        url: resolvedUrl,
        title: resolvedTitle,
        userAgent,
      });
      return true;
    } catch (error) {
      resolutionError = error instanceof Error ? error.message : String(error);
    }
  }

  const finalTarget = sharedLinkTarget(resolvedUrl) ?? target;
  emit({
    open: true,
    loading: false,
    url: finalTarget.href,
    originalUrl: target.href,
    host: finalTarget.host,
    title: resolvedTitle,
    authenticated,
    error: resolutionError,
  });
  return true;
}
