import type { ComponentPropsWithoutRef, ReactNode, Ref } from "react";
import { Icon, type IconName } from "../ui.tsx";
import "./icon-button.css";

export type IconButtonSize = "2xs" | "xs" | "sm" | "md" | "lg";
export type IconButtonShape = "rounded" | "circle";
export type IconButtonVariant = "ghost" | "overlay" | "surface";

export type IconButtonProps = Omit<ComponentPropsWithoutRef<"button">, "children" | "title"> & {
  /** Named icon from `Icon` (e.g. `"close"`). Omit when passing a custom `<svg>` via `children`. */
  icon?: IconName;
  children?: ReactNode;
  /** Accessible name (`aria-label`). Also used for `title` unless `title` is `false` or overridden. */
  label: string;
  title?: string | false;
  size?: IconButtonSize;
  shape?: IconButtonShape;
  variant?: IconButtonVariant;
  ref?: Ref<HTMLButtonElement>;
};

/**
 * Standardized square or circular icon-only button with zero browser-default padding
 * and non-shrinking centered SVG geometry across all sizes and viewports.
 */
export function IconButton({
  icon,
  children,
  label,
  title,
  size = "md",
  shape = "rounded",
  variant = "ghost",
  className = "",
  type = "button",
  ref,
  ...rest
}: IconButtonProps) {
  const classes = [
    "icon-btn",
    size !== "md" ? `icon-btn-${size}` : "",
    shape === "circle" ? "icon-btn-circle" : "",
    variant !== "ghost" ? `icon-btn-${variant}` : "",
    className,
  ]
    .filter(Boolean)
    .join(" ");
  const resolvedTitle = title === false ? undefined : (title ?? label);

  return (
    <button ref={ref} type={type} className={classes} aria-label={label} title={resolvedTitle} {...rest}>
      {children ?? (icon ? <Icon name={icon} /> : null)}
    </button>
  );
}

export type CloseButtonProps = Omit<IconButtonProps, "icon" | "children">;

/** Standardized close / dismiss / remove (`X`) icon button. */
export function CloseButton(props: CloseButtonProps) {
  return <IconButton icon="close" {...props} />;
}
