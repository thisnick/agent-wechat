import { t } from "./i18n.ts";
import type { MinimizedGroupEntry } from "./minimized-groups.ts";
import { threadPreview } from "./thread-preview.ts";
import { Button, Icon } from "./ui.tsx";

export function MinimizedGroupsRow({
  entry,
  latestName,
  divider,
  onOpen,
}: {
  entry: MinimizedGroupEntry;
  latestName: string;
  divider?: boolean;
  onOpen: () => void;
}) {
  const unreadLabel = entry.unreadChats > 0 ? t("threadFold.unreadChats", { count: entry.unreadChats }) : undefined;
  return (
    <div className="thread-list-item" data-minimized-groups-row="true">
      {divider && <div className="pinned-divider" aria-hidden="true" />}
      <button type="button" className="chat-row minimized-groups-row" onClick={onOpen}>
        <span className="minimized-row-tile" aria-hidden="true">
          <Icon name="folder" />
        </span>
        <div className="chat-copy">
          <div className="chat-top">
            <span className="chat-name">{t("threadFold.minimizedGroups")}</span>
            {entry.unreadChats > 0 && <span className="minimized-unread-dot" role="img" aria-label={unreadLabel} title={unreadLabel} />}
          </div>
          <div className="preview-row">
            <span className="preview">{t("threadFold.latestPreview", { name: latestName, preview: threadPreview(entry.latest) })}</span>
          </div>
        </div>
      </button>
    </div>
  );
}

export function MinimizedGroupsHeader({ count, onBack }: { count: number; onBack: () => void }) {
  return (
    <div className="minimized-sidebar-head">
      <div className="minimized-sidebar-bar">
        <Button icon="back" label={t("threadFold.backToChats")} onClick={onBack} />
        <h1 className="minimized-sidebar-title">{t("threadFold.minimizedGroups")}</h1>
        {count > 0 && (
          <>
            <span className="minimized-sidebar-count" aria-hidden="true" title={t("threadFold.minimizedCount", { count })}>
              {count}
            </span>
            <span className="sr-only">{t("threadFold.minimizedCount", { count })}</span>
          </>
        )}
      </div>
    </div>
  );
}

export function MinimizedGroupsEmpty({ onBack }: { onBack: () => void }) {
  return (
    <div className="minimized-empty">
      <Icon name="folder" />
      <p>{t("threadFold.noMinimizedChats")}</p>
      <button type="button" className="minimized-empty-back" onClick={onBack}>
        {t("threadFold.backToChats")}
      </button>
    </div>
  );
}
