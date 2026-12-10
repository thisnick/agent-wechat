import { useEffect, useState } from "react";
import { Info, X } from "lucide-react";
import type { BrowserCache } from "./browser-cache.ts";
import { t } from "./i18n.ts";
import "./info-popover.css";

/**
 * One-time contextual tip persisted in `BrowserCache` once dismissed.
 */
export function DismissibleTip({
  cache,
  tipId,
  text,
  dismissLabel,
  className = "",
}: {
  cache: BrowserCache;
  tipId: string;
  text: string;
  dismissLabel?: string;
  className?: string;
}) {
  const [dismissed, setDismissed] = useState(() => cache.isTipDismissed(tipId));
  useEffect(() => {
    setDismissed(cache.isTipDismissed(tipId));
  }, [cache, tipId]);
  if (dismissed) return null;
  return (
    <div className={`dismissible-tip ${className}`.trim()} role="note">
      <Info size={14} strokeWidth={1.8} className="dismissible-tip-icon" aria-hidden="true" />
      <span className="dismissible-tip-text">{text}</span>
      <button
        type="button"
        className="dismissible-tip-close"
        aria-label={dismissLabel ?? t("main.dismiss")}
        onClick={() => {
          cache.dismissTip(tipId);
          setDismissed(true);
        }}
      >
        <X size={14} strokeWidth={1.8} aria-hidden="true" />
      </button>
    </div>
  );
}
