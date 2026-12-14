import { t } from "./i18n.ts";
import { HorizontalScroller } from "./primitives/horizontal-scroller.tsx";
import { categoryLabel, conversationCategories, type ConversationCategory } from "./conversation-filters.ts";

function UnreadCount({ count }: { count: number }) {
  return (
    <>
      <span className="sr-only">{t("conversationFilterBar.unread", { count })}</span>
      {count > 0 && (
        <span className="filter-unread" aria-hidden="true">
          {count > 99 ? "99+" : count}
        </span>
      )}
    </>
  );
}

export function ConversationFilterBar({
  selected,
  counts,
  onChange,
}: {
  selected: ConversationCategory[];
  counts: Record<ConversationCategory | "total", number>;
  onChange: (categories: ConversationCategory[]) => void;
}) {
  return (
    <div className="conversation-filters" role="group" aria-label={t("conversationFilterBar.conversationCategories")}>
      <button type="button" className="filter-chip" aria-pressed={selected.length === 0} onClick={() => onChange([])}>
        {t("conversationFilterBar.all")}
        <span className="sr-only"> {t("conversationFilterBar.conversations")}</span>
        <UnreadCount count={counts.total} />
      </button>
      <HorizontalScroller
        className="filter-track"
        scrollLeftLabel={t("conversationFilterBar.scrollCategoriesLeft")}
        scrollRightLabel={t("conversationFilterBar.scrollCategoriesRight")}
      >
        {conversationCategories.map(({ id }) => {
          const pressed = selected.includes(id);
          return (
            <button
              type="button"
              key={id}
              className="filter-chip"
              aria-pressed={pressed}
              onClick={() => onChange(pressed ? selected.filter((item) => item !== id) : [...selected, id])}
            >
              {categoryLabel(id)}
              <UnreadCount count={counts[id]} />
            </button>
          );
        })}
      </HorizontalScroller>
    </div>
  );
}
