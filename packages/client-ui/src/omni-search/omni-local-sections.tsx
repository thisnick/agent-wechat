import { Command } from "cmdk";
import type { Connection } from "../connection.ts";
import { t } from "../i18n.ts";
import { router } from "../router.ts";
import { OmniLocalResultRow } from "./omni-search-row.tsx";
import {
  ALL_SCOPE_SECTION_CAP,
  SECTION_SOURCES,
  type FavoritesCoverage,
  type LocalHit,
  type LocalSearchSource,
  type LocalSectionKind,
  type MomentsCoverage,
  type OmniScope,
  type SourcePageState,
} from "./omni-search-types.ts";

/** Local result sections with fast-to-content ordering, 3-item `All` cap + `See all`, pagination, and quiet partial-coverage notes. */
export function OmniLocalSections({
  connection,
  account,
  here,
  scope,
  trimmed,
  visibleSections,
  scopeLabel,
  sectionHits,
  sectionHasMore,
  sectionLoading,
  sectionNeedsScanOlder,
  pages,
  favoritesCoverage,
  momentsCoverage,
  onSelectScope,
  onActivateHit,
  onDetailsHit,
  onOpenChat,
  onOpenOfficialAccount,
  onLoadMoreSection,
  onRetrySource,
  onClose,
}: {
  connection: Connection;
  account: string;
  here: { server: string; account: string };
  scope: OmniScope;
  trimmed: string;
  visibleSections: readonly LocalSectionKind[];
  scopeLabel: (scope: OmniScope) => string;
  sectionHits: (kind: LocalSectionKind) => LocalHit[];
  sectionHasMore: (kind: LocalSectionKind) => boolean;
  sectionLoading: (kind: LocalSectionKind) => boolean;
  sectionNeedsScanOlder: (kind: LocalSectionKind) => boolean;
  pages: Partial<Record<LocalSearchSource, SourcePageState>>;
  favoritesCoverage: FavoritesCoverage | null;
  momentsCoverage: MomentsCoverage | null;
  onSelectScope: (scope: OmniScope) => void;
  onActivateHit: (hit: LocalHit) => void;
  onDetailsHit: (hit: LocalHit) => void;
  onOpenChat: (threadId: string) => void;
  onOpenOfficialAccount: (officialAccountId: string) => void;
  onLoadMoreSection: (kind: LocalSectionKind) => void;
  onRetrySource: (source: LocalSearchSource) => void;
  onClose: () => void;
}) {
  const favoritesNote =
    scope === "favorites" && trimmed && favoritesCoverage && (!favoritesCoverage.synced || favoritesCoverage.pendingDetailsCount > 0)
      ? favoritesCoverage.synced
        ? t("omniSearch.favoritesStillSyncing", { count: favoritesCoverage.pendingDetailsCount })
        : t("omniSearch.favoritesNotSynced")
      : null;

  const momentsNote =
    scope === "moments" && trimmed && momentsCoverage?.partial
      ? momentsCoverage.savedCount === 0
        ? t("omniSearch.momentsNoneSaved")
        : t("omniSearch.momentsSavedCount", { count: momentsCoverage.savedCount })
      : null;

  return (
    <>
      {visibleSections.map((kind) => {
        const allHits = sectionHits(kind);
        const capped = scope === "all" && allHits.length > ALL_SCOPE_SECTION_CAP;
        const renderedHits = scope === "all" ? allHits.slice(0, ALL_SCOPE_SECTION_CAP) : allHits;
        const showSeeAll = scope === "all" && (capped || sectionHasMore(kind));
        const showSyncingBadge = kind === "favorites" && (favoritesCoverage?.pendingDetailsCount ?? 0) > 0;
        const isLoading = sectionLoading(kind);
        const hasMore = sectionHasMore(kind);
        const scanOlder = sectionNeedsScanOlder(kind);

        return (
          <div key={kind} className={`omni-group-wrap${showSeeAll || showSyncingBadge ? " has-head-extras" : ""}`}>
            {(showSeeAll || showSyncingBadge) && (
              <div className="omni-group-extras">
                {showSyncingBadge && <span className="omni-group-badge">{t("omniSearch.syncingBadge")}</span>}
                {showSeeAll && (
                  <button
                    type="button"
                    className="omni-see-all"
                    aria-label={t("omniSearch.seeAllSection", { section: scopeLabel(kind) })}
                    onKeyDown={(event) => {
                      if (event.key === "Enter" || event.key === " ") event.stopPropagation();
                    }}
                    onClick={(event) => {
                      event.stopPropagation();
                      onSelectScope(kind);
                    }}
                  >
                    {t("omniSearch.seeAll")}
                  </button>
                )}
              </div>
            )}
            <Command.Group heading={scopeLabel(kind)}>
              {renderedHits.map((hit) => (
                <OmniLocalResultRow
                  key={`${kind}:${hit.id}`}
                  connection={connection}
                  account={account}
                  hit={hit}
                  onActivate={onActivateHit}
                  onDetails={onDetailsHit}
                  onOpenOfficialAccountChat={onOpenChat}
                  onOpenOfficialAccountProfile={onOpenOfficialAccount}
                />
              ))}

              {SECTION_SOURCES[kind].map(
                (source) =>
                  pages[source]?.error && (
                    <div key={source} className="omni-section-error" role="alert">
                      <span>{pages[source]!.error}</span>
                      <button type="button" className="omni-action" onClick={() => onRetrySource(source)}>
                        {t("omniSearch.tryAgain")}
                      </button>
                    </div>
                  ),
              )}

              {scope !== "all" && (hasMore || isLoading) && (
                <button
                  type="button"
                  className="omni-load-more"
                  aria-label={t("contactsUi.loadMoreSection", { section: scopeLabel(kind) })}
                  disabled={isLoading}
                  onKeyDown={(event) => {
                    if (event.key === "Enter" || event.key === " ") event.stopPropagation();
                  }}
                  onClick={() => onLoadMoreSection(kind)}
                >
                  {isLoading
                    ? t("contactsUi.loadingResults")
                    : scanOlder
                      ? t("omniSearch.searchOlder")
                      : t("contactsUi.loadMore")}
                </button>
              )}
            </Command.Group>
          </div>
        );
      })}

      {favoritesNote && (
        <div className="omni-section-note" role="status">
          <span>{favoritesNote}</span>
          <button
            type="button"
            className="omni-note-link"
            onClick={() => {
              onClose();
              router.push({ name: "favorites", ...here });
            }}
          >
            {t("omniSearch.openFavorites")}
          </button>
        </div>
      )}

      {momentsNote && (
        <div className="omni-section-note" role="status">
          <span>{momentsNote}</span>
          <button
            type="button"
            className="omni-note-link"
            onClick={() => {
              onClose();
              router.push({ name: "moments", ...here });
            }}
          >
            {t("omniSearch.openMoments")}
          </button>
        </div>
      )}
    </>
  );
}
