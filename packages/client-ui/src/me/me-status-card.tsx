import type { NativeContact, NativeContactLabel } from "@agent-wechat/shared";
import { AlertCircle, Clock, EyeOff, Globe, Lock, Sparkles, Trash2, Users } from "lucide-react";
import { emojiText } from "../emoji-text.ts";
import { formatLocale, t } from "../i18n.ts";
import { Spinner } from "../primitives/spinner.tsx";
import { Notice, NoticeDescription, NoticeTitle } from "../ui.tsx";
import { describeStatusVisibility } from "./profile-helpers.ts";
import { StatusIconGlyph } from "./status-icon-glyph.tsx";
import type { OwnStatusHandle } from "./use-own-status.ts";
import "./me-status-card.css";

function formatExpiry(iso: string): string {
  const date = new Date(iso);
  if (Number.isNaN(date.getTime())) return iso;
  return date.toLocaleString(formatLocale(), {
    month: "short",
    day: "numeric",
    hour: "2-digit",
    minute: "2-digit",
  });
}

function VisibilityIcon({ kind }: { kind: "everyone" | "only_me" | "visible_to" | "hidden_from" }) {
  if (kind === "everyone") return <Globe size={13} strokeWidth={1.85} aria-hidden="true" />;
  if (kind === "only_me") return <Lock size={13} strokeWidth={1.85} aria-hidden="true" />;
  if (kind === "visible_to") return <Users size={13} strokeWidth={1.85} aria-hidden="true" />;
  return <EyeOff size={13} strokeWidth={1.85} aria-hidden="true" />;
}

/** Card in Me Hub showing the logged-in account's live 24-hour personal status with set/change/clear controls. */
export function MeStatusCard({
  ownStatus,
  contacts,
  labels,
  onOpenEditor,
}: {
  ownStatus: OwnStatusHandle;
  contacts: readonly NativeContact[];
  labels: readonly NativeContactLabel[];
  onOpenEditor: () => void;
}) {
  const { status, loading, clearing, saving, error, routeUnsupported } = ownStatus;
  const busy = clearing || saving;

  return (
    <section className="me-card me-status-card" aria-label={t("me.statusTitle")}>
      <div className="me-status-header">
        <div className="me-status-heading">
          <span className="me-status-heading-title">{t("me.statusTitle")}</span>
          <span className="me-status-heading-sub">{t("me.statusActive24h")}</span>
        </div>
        {!routeUnsupported && (
          <div className="me-status-actions">
            {status ? (
              <>
                <button type="button" className="me-row-link" disabled={busy} onClick={onOpenEditor}>
                  {t("me.statusChange")}
                </button>
                <button type="button" className="me-status-clear-btn" disabled={busy} onClick={() => void ownStatus.clearStatus().catch(() => {})}>
                  {clearing ? <Spinner size="sm" /> : <Trash2 size={13} strokeWidth={1.85} aria-hidden="true" />}
                  <span>{clearing ? t("me.statusClearing") : t("me.statusClear")}</span>
                </button>
              </>
            ) : (
              <button type="button" className="me-btn is-primary me-status-set-btn" disabled={busy || loading} onClick={onOpenEditor}>
                <Sparkles size={14} strokeWidth={1.9} aria-hidden="true" />
                <span>{t("me.statusSet")}</span>
              </button>
            )}
          </div>
        )}
      </div>

      {routeUnsupported ? (
        <Notice>
          <NoticeTitle>{t("me.statusHubUpdateTitle")}</NoticeTitle>
          <NoticeDescription>{t("me.statusHubUpdateDescription")}</NoticeDescription>
        </Notice>
      ) : (
        <>
          {error && (
            <div className="me-status-error" role="alert">
              <AlertCircle size={14} strokeWidth={1.85} aria-hidden="true" />
              <span>{error}</span>
              <button type="button" className="me-row-link" onClick={() => void ownStatus.refresh()}>
                {t("me.retry")}
              </button>
            </div>
          )}

          {loading && !status ? (
            <div className="me-status-loading" role="status" aria-live="polite">
              <Spinner size="sm" tone="accent" />
              <span>{t("me.statusLoading")}</span>
            </div>
          ) : status ? (
            <div className="me-status-active">
              <div className="me-status-pill-row">
                <span className="me-status-icon-pill">
                  <StatusIconGlyph iconId={status.iconId} size={15} />
                  <span>{emojiText(status.iconLabel || status.iconId)}</span>
                </span>
                <span className="me-status-meta-item">
                  <Clock size={12.5} strokeWidth={1.8} aria-hidden="true" />
                  <span>{t("me.statusExpiresAt", { time: formatExpiry(status.expiresAt) })}</span>
                </span>
              </div>
              {status.text && <p className="me-status-text">{emojiText(status.text)}</p>}
              <div className="me-status-audience">
                <VisibilityIcon kind={status.visibility.kind} />
                <span>{t("me.statusAudienceBanner", { audience: describeStatusVisibility(status.visibility, contacts, labels) })}</span>
              </div>
            </div>
          ) : (
            <p className="me-status-empty">{t("me.statusEmptyHint")}</p>
          )}
        </>
      )}
    </section>
  );
}
