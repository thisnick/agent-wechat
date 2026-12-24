import type { LocationCard } from "@agent-wechat/shared";

// Google's road map uses GCJ-02 in mainland China, as WeChat does, so links
// carry WeChat's own numbers and not the WGS-84 position the app shows.
// WeChat's POI ID is not a Google Place ID.
export type MapPlace = Pick<LocationCard, "latitude" | "longitude"> & Partial<Pick<LocationCard, "wechatLatitude" | "wechatLongitude">>;

/** WeChat's own numbers. A daemon from before they had fields of their own gives them as the position. */
function mapPoint(location: MapPlace) {
  return { latitude: location.wechatLatitude ?? location.latitude, longitude: location.wechatLongitude ?? location.longitude };
}

export function googleMapsCoordinateTarget(location: MapPlace) {
  const { latitude, longitude } = mapPoint(location);
  if (!Number.isFinite(latitude) || !Number.isFinite(longitude) || Math.abs(latitude) > 90 || Math.abs(longitude) > 180) return null;
  const url = new URL("https://www.google.com/maps/search/");
  url.searchParams.set("api", "1");
  url.searchParams.set("query", `${latitude}, ${longitude}`);
  return url.href;
}

export function googleMapsLocationTarget(location: Pick<LocationCard, "name" | "address"> & MapPlace) {
  const { latitude, longitude } = mapPoint(location);
  const parts = [location.name, location.address].map((value) => value?.trim()).filter((value): value is string => !!value);
  if (!parts.length || parts.some((value) => /[\u0000-\u001f\u007f]/.test(value))) return null;
  const place = [...new Set(parts)].join(", ");
  // This supplies search context, not a guaranteed geographic boundary.
  const query = googleMapsCoordinateTarget(location) ? `${place} near ${latitude}, ${longitude}` : place;
  const url = new URL("https://www.google.com/maps/search/");
  url.searchParams.set("api", "1");
  url.searchParams.set("query", query);
  return url.href.length <= 2048 ? url.href : null;
}
