import type { ComponentPropsWithoutRef, Ref } from "react";
import { t } from "../i18n.ts";
import { Icon } from "../ui.tsx";
import "./search-trigger.css";

export type SearchTriggerProps = Omit<ComponentPropsWithoutRef<"button">, "children" | "onClick" | "onFocus" | "type"> & {
  /** Called when the trigger is activated via click, keyboard, or focus. */
  onOpen: () => void;
  /** Visible label and accessible name (`aria-label`). Defaults to localized "Search everything". */
  label?: string;
  /** Optional tooltip (`title`) naming the active tab's default search scope. */
  title?: string;
  ref?: Ref<HTMLButtonElement>;
};

/**
 * Shared sidebar search trigger button that opens OmniSearch in the active tab's scope.
 * Keeps the same visual appearance, label, focus, click, and keyboard behavior across tabs.
 */
export function SearchTrigger({ onOpen, label = t("contactsUi.searchEverything"), title, className = "", disabled = false, ref, ...rest }: SearchTriggerProps) {
  const classes = className ? `search search-trigger ${className}` : "search search-trigger";
  const handleOpen = () => {
    if (!disabled) onOpen();
  };

  return (
    <button
      ref={ref}
      type="button"
      title={title}
      className={classes}
      disabled={disabled}
      aria-label={label}
      onFocus={handleOpen}
      onClick={handleOpen}
      {...rest}
    >
      <Icon name="search" />
      <span>{label}</span>
    </button>
  );
}
