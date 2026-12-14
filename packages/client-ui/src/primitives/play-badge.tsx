import { Play } from "lucide-react";
import "./play-badge.css";

export type PlayBadgeSize = "xs" | "sm" | "md" | "lg";

const PLAY_ICON_SIZES: Record<PlayBadgeSize, number> = {
  xs: 10,
  sm: 14,
  md: 18,
  lg: 22,
};

export interface PlayBadgeProps {
  /** Visual diameter preset (`xs` 18px, `sm` 28px, `md` 40px, `lg` 56px). Defaults to `"md"`. */
  size?: PlayBadgeSize;
  /** Optional extra CSS classes for positioning or parent hover hooks. */
  className?: string;
  /** Decorative by default (`true`) since the parent button or poster owns the accessible label. */
  "aria-hidden"?: boolean | "true" | "false";
}

/**
 * Shared domain-agnostic circular video play overlay badge primitive.
 * Renders a filled Lucide `Play` glyph with optical rightward alignment inside a circular scrim.
 */
export function PlayBadge({ size = "md", className, "aria-hidden": ariaHidden = true }: PlayBadgeProps) {
  const classes = `ui-play-badge ui-play-badge--${size}${className ? ` ${className}` : ""}`;
  return (
    <span className={classes} aria-hidden={ariaHidden}>
      <Play size={PLAY_ICON_SIZES[size]} fill="currentColor" strokeWidth={1.5} aria-hidden="true" />
    </span>
  );
}
