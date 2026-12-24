import type { LocationCard } from "@agent-wechat/shared";

// Google's road map uses GCJ-02 in mainland China, as WeChat does, so links
// carry WeChat's own numbers and not the WGS-84 position the app shows.
// WeChat's POI ID is not a Google Place ID.
export function googleMapsCoordinateTarget(location: Pick<LocationCard, "wechatLatitude" | "wechatLongitude">) {
  if (
    !Number.isFinite(location.wechatLatitude) ||
    !Number.isFinite(location.wechatLongitude) ||
    Math.abs(location.wechatLatitude) > 90 ||
    Math.abs(location.wechatLongitude) > 180
  )
    return null;
  const url = new URL("https://www.google.com/maps/search/");
  url.searchParams.set("api", "1");
  url.searchParams.set("query", `${location.wechatLatitude}, ${location.wechatLongitude}`);
  return url.href;
}

export function googleMapsLocationTarget(location: Pick<LocationCard, "name" | "address" | "wechatLatitude" | "wechatLongitude">) {
  const parts = [location.name, location.address].map((value) => value?.trim()).filter((value): value is string => !!value);
  if (!parts.length || parts.some((value) => /[\u0000-\u001f\u007f]/.test(value))) return null;
  const place = [...new Set(parts)].join(", ");
  // This supplies search context, not a guaranteed geographic boundary.
  const query = googleMapsCoordinateTarget(location) ? `${place} near ${location.wechatLatitude}, ${location.wechatLongitude}` : place;
  const url = new URL("https://www.google.com/maps/search/");
  url.searchParams.set("api", "1");
  url.searchParams.set("query", query);
  return url.href.length <= 2048 ? url.href : null;
}
