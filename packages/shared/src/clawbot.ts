/**
 * Whether this is a WeChat ClawBot chat. It takes text, images, videos, files
 * and voice notes, and no other kind of message.
 */
export function isClawBotChat(id: string | null | undefined): boolean {
  return !!id?.endsWith("@weclaw");
}
