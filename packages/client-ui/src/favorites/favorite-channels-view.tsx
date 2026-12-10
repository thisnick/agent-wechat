import type { Favorite } from "@agent-wechat/shared";
import { ChannelsCard } from "../channels-card.tsx";
import type { Connection } from "../connection.ts";

export { type FavoriteChannelsInfo, favoriteChannelsOf } from "../use-channels-media.ts";

/**
 * Shared Channels video / live renderer for saved Channels favorites (`type: "channels"`),
 * backed by the unified `ChannelsCard` + `useChannelsMedia` hook shared with Chat and Moments.
 */
export function FavoriteChannelsView({ connection, account, favorite }: { connection: Connection; account: string; favorite: Favorite }) {
  return <ChannelsCard source={{ kind: "favorite", connection, account, favorite }} showActionsBar />;
}
