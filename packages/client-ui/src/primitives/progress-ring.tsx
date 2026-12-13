import type { ReactNode } from "react";
import "./spinner.css";
import "./progress-ring.css";

const RING_RADIUS = 10.5;
const RING_STROKE = 2.5;
const RING_CIRCUMFERENCE = 2 * Math.PI * RING_RADIUS;

export type ProgressRingProps = {
  /** Determinate progress (`0..100`), or `undefined` for an indeterminate spinning arc. */
  progress?: number;
  /** Optional stationary center content (such as a cancel `X` icon) that never rotates with the ring. */
  children?: ReactNode;
  className?: string;
};

/**
 * Even-parity `24×24` SVG progress/indeterminate ring whose spinning arc is decoupled
 * from its stationary centered icon slot so the center icon never wobbles or sub-pixel shifts.
 */
export function ProgressRing({ progress, children, className = "" }: ProgressRingProps) {
  const indeterminate = progress === undefined || !Number.isFinite(progress);
  const clamped = indeterminate ? 25 : Math.max(0, Math.min(100, progress));
  const dashOffset = RING_CIRCUMFERENCE * (1 - clamped / 100);
  const classes = ["progress-ring", indeterminate ? "is-indeterminate" : "", className].filter(Boolean).join(" ");

  return (
    <span className={classes}>
      <svg className="progress-ring-svg" viewBox="0 0 24 24" aria-hidden="true">
        <circle className="progress-ring-track" cx={12} cy={12} r={RING_RADIUS} strokeWidth={RING_STROKE} />
        <circle
          className="progress-ring-arc"
          cx={12}
          cy={12}
          r={RING_RADIUS}
          strokeWidth={RING_STROKE}
          strokeDasharray={RING_CIRCUMFERENCE}
          strokeDashoffset={dashOffset}
        />
      </svg>
      {children ? <span className="progress-ring-center">{children}</span> : null}
    </span>
  );
}
