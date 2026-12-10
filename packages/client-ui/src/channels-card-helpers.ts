/** Pure display helpers shared by chat and Moments Channels cards. */

export function formatChannelsDuration(durationSeconds?: number | null): string | undefined {
  if (typeof durationSeconds !== "number" || !Number.isFinite(durationSeconds) || durationSeconds <= 0) {
    return undefined;
  }
  const whole = Math.floor(durationSeconds);
  if (whole <= 0) return undefined;
  return `${Math.floor(whole / 60)}:${String(whole % 60).padStart(2, "0")}`;
}

export function channelsVideoTitle(title: string | null | undefined, sourceName: string | null | undefined, fallback: string): string {
  return title?.trim() || sourceName?.trim() || fallback;
}

export function channelsVideoSourceLine(channelsLabel: string, sourceName: string | null | undefined, duration: string | undefined, playable: boolean): string {
  return [channelsLabel, sourceName?.trim(), playable ? undefined : duration].filter(Boolean).join(" · ");
}
