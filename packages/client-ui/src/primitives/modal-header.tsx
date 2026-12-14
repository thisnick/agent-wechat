import { X } from "lucide-react";
import type { ReactNode, Ref } from "react";
import { t } from "../i18n.ts";
import "./modal-header.css";

export interface ModalHeaderProps {
  /** Primary dialog heading. */
  title: ReactNode;
  /** Optional id applied to the heading element so `<dialog aria-labelledby={titleId}>` binds cleanly. */
  titleId?: string;
  /** Semantic heading level (`"h2"` by default). */
  headingLevel?: "h2" | "h3";
  /** Optional secondary line or metadata rendered below the title. */
  subtitle?: ReactNode;
  /** Optional leading control (for example, a back button or icon) before the title block. */
  leading?: ReactNode;
  /** Optional extra action controls rendered beside the close button. */
  actions?: ReactNode;
  /** Close handler; when provided, renders the standard top-right close button. */
  onClose?: () => void;
  /** Accessible label for the close button (defaults to the localized "Close" label). */
  closeLabel?: string;
  /** Disables the close button while an async submission is in flight. */
  closeDisabled?: boolean;
  /** Optional ref forwarded to the close button for explicit focus management. */
  closeButtonRef?: Ref<HTMLButtonElement>;
  /** Optional extra class name(s) appended to `.modal-header`. */
  className?: string;
}

/** Shared accessible header primitive for modal dialogs. */
export function ModalHeader({
  title,
  titleId,
  headingLevel = "h2",
  subtitle,
  leading,
  actions,
  onClose,
  closeLabel,
  closeDisabled = false,
  closeButtonRef,
  className,
}: ModalHeaderProps) {
  const Heading = headingLevel;
  const hasSubtitle = subtitle != null && subtitle !== false && subtitle !== "";
  const hasTrailing = (actions != null && actions !== false) || Boolean(onClose);
  const resolvedCloseLabel = closeLabel ?? t("contactsUi.close");
  const rootClassName = ["modal-header", hasSubtitle ? "has-subtitle" : "", className ?? ""].filter(Boolean).join(" ");

  return (
    <header className={rootClassName}>
      {leading != null && leading !== false && <div className="modal-header-leading">{leading}</div>}
      <div className="modal-header-copy">
        <Heading id={titleId} className="modal-header-title">
          {title}
        </Heading>
        {hasSubtitle && <div className="modal-header-subtitle">{subtitle}</div>}
      </div>
      {hasTrailing && (
        <div className="modal-header-actions">
          {actions}
          {onClose && (
            <button
              ref={closeButtonRef}
              type="button"
              className="icon-btn modal-header-close"
              aria-label={resolvedCloseLabel}
              title={resolvedCloseLabel}
              disabled={closeDisabled}
              onClick={onClose}
            >
              <X size={18} strokeWidth={1.8} aria-hidden="true" />
            </button>
          )}
        </div>
      )}
    </header>
  );
}
