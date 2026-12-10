import { Bookmark, Plus } from "lucide-react";
import type { Connection } from "../connection.ts";
import { DismissibleTip } from "../dismissible-tip.tsx";
import { t } from "../i18n.ts";
import { router } from "../router.ts";
import type { ViewRoute } from "../routes.ts";
import { Notice, NoticeAction, NoticeDescription, NoticeTitle } from "../ui.tsx";
import { FavoriteCreate } from "./favorite-create.tsx";
import { FavoriteDetail } from "./favorite-detail.tsx";
import { FAVORITES_CHAT_TIP_ID, parseFavoriteRouteId } from "./favorites-helpers.ts";
import type { FavoritesState } from "./use-favorites.ts";
import "./favorites.css";

/** Right-hand workspace pane for Favorites: item detail, new note/text editor, or calm empty state. */
export function FavoritesWorkspace({
  connection,
  here,
  view,
  favorites,
}: {
  connection: Connection;
  here: { server: string; account: string };
  view: Extract<ViewRoute, { name: "favorites" | "favorite" | "favorite-new" }>;
  favorites: FavoritesState;
}) {
  if (view.name === "favorite-new") {
    return (
      <main className="workspace fav-workspace">
        <FavoriteCreate connection={connection} here={here} favorites={favorites} />
      </main>
    );
  }

  const parsedId = view.name === "favorite" ? parseFavoriteRouteId(view.favorite) : null;
  if (view.name === "favorite" && parsedId != null) {
    return (
      <main className="workspace fav-workspace">
        <FavoriteDetail key={parsedId} connection={connection} here={here} favoriteId={parsedId} favorites={favorites} />
      </main>
    );
  }

  const hasItems = favorites.items.length > 0;

  return (
    <main className="workspace fav-workspace">
      <div className="fav-empty-stage">
        {favorites.securityCheckRequired && (
          <div className="fav-inline-notice fav-empty-notice">
            <Notice tone="error">
              <NoticeTitle>{t("favorites.securityCheckTitle")}</NoticeTitle>
              <NoticeDescription>{t("favorites.securityCheckBody")}</NoticeDescription>
              <NoticeAction>
                <button type="button" onClick={favorites.retry}>
                  {t("favorites.retry")}
                </button>
              </NoticeAction>
            </Notice>
          </div>
        )}
        {favorites.error && !favorites.securityCheckRequired && (
          <div className="fav-inline-notice fav-empty-notice">
            <Notice tone="error">
              <NoticeTitle>{t("favorites.couldntLoadList")}</NoticeTitle>
              <NoticeDescription>{favorites.error}</NoticeDescription>
              <NoticeAction>
                <button type="button" onClick={favorites.retry}>
                  {t("favorites.retry")}
                </button>
              </NoticeAction>
            </Notice>
          </div>
        )}
        <div className="fav-empty-content">
          <span className="fav-empty-icon" aria-hidden="true">
            <Bookmark size={24} strokeWidth={1.6} />
          </span>
          <h2>{hasItems ? t("favorites.selectItemHeading") : t("favorites.emptyHeading")}</h2>
          <p>{hasItems ? t("favorites.selectItemBody") : t("favorites.emptyBody")}</p>
          <button type="button" className="fav-empty-cta" onClick={() => router.push({ name: "favorite-new", ...here })}>
            <Plus size={15} strokeWidth={2.2} aria-hidden="true" />
            <span>{t("favorites.newNote")}</span>
          </button>
          <DismissibleTip cache={connection.cache} tipId={FAVORITES_CHAT_TIP_ID} text={t("favorites.chatSaveTip")} className="fav-empty-tip" />
        </div>
      </div>
    </main>
  );
}
