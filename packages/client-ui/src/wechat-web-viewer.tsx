import { useState, useSyncExternalStore } from "react";
import { Copy, ExternalLink, RefreshCw, ShieldCheck, X } from "lucide-react";
import { t } from "./i18n.ts";
import {
  closeWeChatWebViewer,
  getWeChatWebViewerSnapshot,
  subscribeWeChatWebViewer,
} from "./wechat-web-viewer.ts";
import "./wechat-web-viewer.css";

export function WeChatWebViewerDialog() {
  const state = useSyncExternalStore(subscribeWeChatWebViewer, getWeChatWebViewerSnapshot);
  const [reloadKey, setReloadKey] = useState(0);
  const [copied, setCopied] = useState(false);

  if (!state.open) return null;

  const copyLink = async () => {
    try {
      await navigator.clipboard?.writeText(state.url);
      setCopied(true);
      setTimeout(() => setCopied(false), 1800);
    } catch {
      // Ignore clipboard denials in headless/restricted contexts.
    }
  };

  const sameOrigin = (() => {
    try {
      return typeof window !== "undefined" && new URL(state.url).origin === window.location.origin;
    } catch {
      return true;
    }
  })();
  const frameSandbox = sameOrigin
    ? "allow-scripts allow-forms allow-popups"
    : "allow-scripts allow-same-origin allow-forms allow-popups";

  return (
    <div className="wechat-webviewer-backdrop" role="dialog" aria-modal="true" aria-label={state.title}>
      <div className="wechat-webviewer-sheet">
        <header className="wechat-webviewer-bar">
          <div className="wechat-webviewer-meta">
            <strong className="wechat-webviewer-title">{state.title}</strong>
            <span className="wechat-webviewer-host">
              {state.authenticated && (
                <span className="wechat-webviewer-auth" title={t("webViewer.authenticated")}>
                  <ShieldCheck size={14} />
                  {t("webViewer.authenticated")}
                </span>
              )}
              <span>{state.host}</span>
            </span>
          </div>
          <div className="wechat-webviewer-actions">
            <button
              type="button"
              className="wechat-webviewer-btn"
              title={t("webViewer.reload")}
              aria-label={t("webViewer.reload")}
              onClick={() => setReloadKey((k) => k + 1)}
            >
              <RefreshCw size={15} />
            </button>
            <button
              type="button"
              className="wechat-webviewer-btn"
              title={t("webViewer.copyLink")}
              aria-label={t("webViewer.copyLink")}
              onClick={() => void copyLink()}
            >
              <Copy size={15} />
              {copied && <span className="wechat-webviewer-copied">{t("webViewer.copied")}</span>}
            </button>
            <a
              className="wechat-webviewer-btn"
              href={state.url}
              target="_blank"
              rel="noopener noreferrer"
              title={t("webViewer.openInBrowser")}
              aria-label={t("webViewer.openInBrowser")}
            >
              <ExternalLink size={15} />
            </a>
            <button
              type="button"
              className="wechat-webviewer-btn"
              title={t("webViewer.close")}
              aria-label={t("webViewer.close")}
              onClick={closeWeChatWebViewer}
            >
              <X size={16} />
            </button>
          </div>
        </header>
        {state.error && <div className="wechat-webviewer-notice">{t("webViewer.fallbackNotice")}</div>}
        <div className="wechat-webviewer-body">
          {state.loading ? (
            <div className="wechat-webviewer-loading">{t("webViewer.authorizing")}</div>
          ) : (
            <iframe
              key={`${state.url}:${reloadKey}`}
              className="wechat-webviewer-frame"
              src={state.url}
              title={state.title}
              sandbox={frameSandbox}
              referrerPolicy="no-referrer"
            />
          )}
        </div>
      </div>
    </div>
  );
}
