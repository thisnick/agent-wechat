import type { ComponentPropsWithoutRef, MouseEventHandler, ReactNode, Ref } from "react";
import { Spinner } from "./spinner.tsx";
import "./switch.css";

export type SwitchTone = "default" | "destructive";

export type SwitchProps = Omit<ComponentPropsWithoutRef<"button">, "onChange" | "role"> & {
  /** Current on/off state. Ignored visually and omitted from ARIA when `unknown` is `true`. */
  checked: boolean;
  /** Called with the next boolean state (`!checked`) when an interactive switch is clicked. */
  onChange?: (checked: boolean) => void;
  /** Optional convenience toggle callback when the caller only needs the toggle event. */
  onToggle?: () => void;
  /** Checked track color tone (`"default"` uses `--accent`; `"destructive"` uses red). */
  tone?: SwitchTone;
  /**
   * Renders the indeterminate/unknown (`−`) track and omits `role="switch"` / `aria-checked`
   * so assistive technology does not announce an unverified on/off state.
   */
  unknown?: boolean;
  /**
   * Explicit ARIA role override. Defaults to `"switch"` when `unknown` is false and is omitted
   * when `unknown` is true. Pass `null` to omit `role="switch"` and `aria-checked` even when
   * rendering a non-unknown track (for example, an unsupported setting that opens help).
   */
  role?: "switch" | null;
  /** Accessible label (`aria-label`) when no `<label>` or `aria-labelledby` is associated. */
  label?: string;
  /** Shows an inline extra-small `<Spinner>` beside the track while saving. */
  loading?: boolean;
  /** Optional row content rendered before the track so the entire row acts as one switch button. */
  children?: ReactNode;
  /** Optional ref forwarded to the underlying `<button>` element. */
  ref?: Ref<HTMLButtonElement>;
};

/**
 * Standardized accessible toggle switch primitive supporting standalone pills, full-row toggles,
 * destructive actions, unknown/unavailable states, inline saving indicators, and ref forwarding.
 */
export function Switch({
  checked,
  onChange,
  onToggle,
  tone = "default",
  unknown = false,
  role,
  label,
  loading = false,
  children,
  className = "",
  type = "button",
  disabled,
  onClick,
  ref,
  "aria-label": ariaLabel,
  "aria-disabled": ariaDisabled,
  ...rest
}: SwitchProps) {
  const hasChildren = children !== undefined && children !== null && children !== false;
  const resolvedRole = role === null || unknown ? undefined : (role ?? "switch");
  const resolvedAriaLabel = ariaLabel ?? label;
  const isChecked = !unknown && checked;
  const isAriaDisabled = ariaDisabled === true || ariaDisabled === "true";

  const classes = [
    "ui-switch",
    hasChildren ? "ui-switch--row" : "",
    tone === "destructive" ? "ui-switch--destructive" : "",
    isChecked ? "is-checked" : "",
    unknown ? "is-unknown" : "",
    className,
  ]
    .filter(Boolean)
    .join(" ");

  const handleClick: MouseEventHandler<HTMLButtonElement> = (event) => {
    onClick?.(event);
    if (event.defaultPrevented || disabled || isAriaDisabled || unknown) return;
    onChange?.(!checked);
    onToggle?.();
  };

  return (
    <button
      ref={ref}
      type={type}
      className={classes}
      role={resolvedRole}
      aria-checked={resolvedRole === "switch" ? checked : undefined}
      aria-label={resolvedAriaLabel}
      aria-disabled={ariaDisabled}
      disabled={disabled}
      onClick={handleClick}
      {...rest}
    >
      {children}
      <span className="ui-switch-control">
        {loading && <Spinner size="xs" />}
        <span className="ui-switch-track" aria-hidden="true">
          {unknown ? <span className="ui-switch-unknown">−</span> : <span className="ui-switch-thumb" />}
        </span>
      </span>
    </button>
  );
}
