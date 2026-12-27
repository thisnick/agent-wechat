import { Command } from "cmdk";
import type { Connection } from "../connection.ts";
import { t } from "../i18n.ts";
import { router } from "../router.ts";
import { OmniLocalResultRow } from "./omni-search-row.tsx";
import {
  ALL_SCOPE_SECTION_CAP,
  LOCAL_SCOPE_MIN_HUB_VERSION,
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
  stale = false,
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
  stale?: boolean;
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

  const unsupportedScopeVersion =
    !stale && scope !== "all" && SECTION_SOURCES[scope].some((source) => Boolean(pages[source]?.unsupported)) ? LOCAL_SCOPE_MIN_HUB_VERSION[scope] : undefined;

  return (
    <>
      {visibleSections.map((kind) => {
        const allHits = sectionHits(kind);
        const capped = scope === "all" && allHits.length > ALL_SCOPE_SECTION_CAP;
        const renderedHits = scope === "all" ? allHits.slice(0, ALL_SCOPE_SECTION_CAP) : allHits;
        const showSyncingBadge = !stale && kind === "favorites" && (favoritesCoverage?.pendingDetailsCount ?? 0) > 0;
        const isLoading = sectionLoading(kind);
        const hasMore = sectionHasMore(kind);
        const scanOlder = sectionNeedsScanOlder(kind);
        const hasNextCursor = SECTION_SOURCES[kind].some((source) => Boolean(pages[source]?.nextCursor));
        const showSeeAll = !stale && scope === "all" && allHits.length > 0 && (capped || hasMore);
        const showAllScopeScanOlder = !stale && scope === "all" && allHits.length === 0 && hasNextCursor;

        return (
          <div key={kind} className={`omni-group-wrap${showSeeAll || showSyncingBadge ? " has-head-extras" : ""}${stale ? " is-stale" : ""}`}>
            {(showSeeAll || showSyncingBadge) && (
              <div className="omni-group-extras">
                {showSyncingBadge && <span className="omni-group-badge">{t("omniSearch.syncingBadge")}</span>}
                {showSeeAll && (
                  <button
                    type="button"
                    className="omni-see-all"
                    aria-label={t("omniSearch.seeAllSection", { section: scopeLabel(kind) })}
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
                  disabled={stale}
                  onActivate={onActivateHit}
                  onDetails={onDetailsHit}
                  onOpenOfficialAccountChat={onOpenChat}
                  onOpenOfficialAccountProfile={onOpenOfficialAccount}
                />
              ))}

              {!stale &&
                SECTION_SOURCES[kind].map((source) => {
                  const error = pages[source]?.error;
                  if (!error) return null;
                  return (
                    <div key={source} className="omni-section-error" role="alert">
                      <span>{error}</span>
                      <button type="button" className="omni-action" onClick={() => onRetrySource(source)}>
                        {t("omniSearch.tryAgain")}
                      </button>
                    </div>
                  );
                })}

              {!stale && (showAllScopeScanOlder || (scope !== "all" && (hasMore || isLoading))) && (
                <button
                  type="button"
                  className="omni-load-more"
                  aria-label={t("contactsUi.loadMoreSection", { section: scopeLabel(kind) })}
                  disabled={isLoading}
                  onClick={() => onLoadMoreSection(kind)}
                >
                  {isLoading ? t("contactsUi.loadingResults") : scanOlder ? t("omniSearch.searchOlder") : t("contactsUi.loadMore")}
                </button>
              )}
            </Command.Group>
          </div>
        );
      })}

      {unsupportedScopeVersion && (
        <div className="omni-section-note" role="status">
          <span>{t("omniSearch.hubUpdateScope", { scope: scopeLabel(scope), version: unsupportedScopeVersion })}</span>
        </div>
      )}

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
