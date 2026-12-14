const MAX_TYPING_THREAD_ID_BYTES = 256;

// Matches `peer_classification::system_peer` in `wechat-core` (non-`@`, non-`gh_` entries).
const TYPING_SYSTEM_PEERS = new Set([
  "filehelper",
  "weixin",
  "weibo",
  "fmessage",
  "floatbottle",
  "medianote",
  "qmessage",
  "tmessage",
  "masssendapp",
  "newsapp",
  "blogapp",
  "qqmail",
  "qqsync",
  "lbsapp",
  "shakeapp",
  "brandsessionholder",
  "brandservicesessionholder",
  "appbrandcustomerservicemsg",
  "service_officialaccounts",
  "notifymessage",
  "notification_messages",
  "wa_app_kefu_message",
  "wxzhifu",
]);

/**
 * True when `threadId` has the shape of a 1:1 personal WeChat peer that can
 * receive typing indicators (excludes groups, WeCom, official accounts,
 * built-in system threads, and self).
 */
export function isTypingSupportedThread(threadId: string | null | undefined, ownUsername?: string | null): threadId is string {
  if (!threadId || threadId.length > MAX_TYPING_THREAD_ID_BYTES) return false;
  if (ownUsername && threadId === ownUsername) return false;
  for (let i = 0; i < threadId.length; i++) {
    const code = threadId.charCodeAt(i);
    if (code < 0x20 || code === 0x7f) return false;
  }
  if (threadId.includes("@") || threadId.startsWith("gh_")) return false;
  return !TYPING_SYSTEM_PEERS.has(threadId);
}
