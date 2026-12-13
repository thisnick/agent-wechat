import type { CSSProperties } from "react";
import "./spinner.css";

export type SpinnerSize = "xs" | "sm" | "md" | "lg";
export type SpinnerTone = "current" | "accent" | "light";

export interface SpinnerProps {
  /** Visual diameter preset (`xs` 14px, `sm` 18px, `md` 24px, `lg` 32px). Defaults to `"sm"`. */
  size?: SpinnerSize;
  /** Color tone for track and active arc. Defaults to `"current"`. */
  tone?: SpinnerTone;
  /** Accessible status label. When omitted, renders `aria-hidden="true"`. */
  label?: string;
  /** Optional extra CSS classes for layout, positioning, or semantic hooks. */
  className?: string;
  /** Optional inline styles (e.g. gesture-driven pull-to-refresh rotation). */
  style?: CSSProperties;
}

/**
 * Shared zero-dependency loading spinner primitive.
 * Renders a decorative (`aria-hidden="true"`) ring when `label` is omitted,
 * or an announced `role="status"` indicator when `label` is provided.
 */
export function Spinner({ size = "sm", tone = "current", label, className, style }: SpinnerProps) {
  const classes = `ui-spinner ui-spinner--${size} ui-spinner--tone-${tone}${className ? ` ${className}` : ""}`;
  const statusLabel = label?.trim();
  if (statusLabel) {
    return <span className={classes} style={style} role="status" aria-label={statusLabel} />;
  }
  return <span className={classes} style={style} aria-hidden="true" />;
}
