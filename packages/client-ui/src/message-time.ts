import { formatLocale } from "./i18n.ts";

export function messageDate(value: string | null): Date {
  return new Date(
    value && /^\d+$/.test(value) ? Number(value) * 1000 : value ?? 0,
  );
}
export function messageTime(value: string | null): string {
  return value
    ? messageDate(value).toLocaleTimeString(formatLocale(), {
        hour: "2-digit",
        minute: "2-digit",
      })
    : "";
}
