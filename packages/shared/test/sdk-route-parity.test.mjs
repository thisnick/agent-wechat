// Every daemon HTTP route has an SDK method, and every SDK method reaches a
// route. The routes come from interfaces/http/routes.txt, which `pnpm
// interfaces` generates from the daemon's route table. Each method below is
// called once against a fetch that records the request and answers `{}`; the
// method may then reject the answer, which is fine, since only the request
// matters here.
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";
import { NativeCallMediaClient, NativeWeChatClient } from "../src/native-client.ts";

const A = "acct";
const KEY = "key-1";
const REVISION = "0".repeat(64);

/** Routes the SDK has no method for, each with the reason. Keep this short. */
const NOT_IN_SDK = {
  "POST /v1/accounts/{a}/disconnect": "The same action as POST /v1/accounts/{a}/auth/disconnect, which disconnect() uses.",
  "POST /v1/accounts/{a}/unsafe/rpc":
    "Opt-in unsupported escape hatch; intentionally omitted from NativeWeChatClient so client-ui and OpenClaw callers cannot reach it.",
  "GET /v1/accounts/{a}/unsafe/pushes/stream":
    "Opt-in unsupported escape hatch; intentionally omitted from NativeWeChatClient so client-ui and OpenClaw callers cannot reach it.",
  "GET /v1/accounts/{a}/unsafe/pushes":
    "Opt-in unsupported escape hatch; intentionally omitted from NativeWeChatClient so client-ui and OpenClaw callers cannot reach it.",
  "GET /v1/accounts/{a}/unsafe/pushes/{id}":
    "Opt-in unsupported escape hatch; intentionally omitted from NativeWeChatClient so client-ui and OpenClaw callers cannot reach it.",
  "POST /v1/accounts/{a}/unsafe/pushes/{id}/ack":
    "Opt-in unsupported escape hatch; intentionally omitted from NativeWeChatClient so client-ui and OpenClaw callers cannot reach it.",
  "GET /v1/accounts/{a}/unsafe/messages/{id}/raw":
    "Opt-in unsupported escape hatch; intentionally omitted from NativeWeChatClient so client-ui and OpenClaw callers cannot reach it.",
  "POST /v1/accounts/{a}/unsafe/projections/messages":
    "Opt-in unsupported escape hatch; intentionally omitted from NativeWeChatClient so client-ui and OpenClaw callers cannot reach it.",
  "DELETE /v1/accounts/{a}/unsafe/projections/{id}":
    "Opt-in unsupported escape hatch; intentionally omitted from NativeWeChatClient so client-ui and OpenClaw callers cannot reach it.",
};

/** Prototype members that are not API calls: transport and shared helpers. */
const HELPERS = new Set([
  "constructor",
  "request",
  "response",
  "readBounded",
  "sendCard",
  "favoriteChange",
  "submitForward",
  "contactMutation",
  "groupMutation",
  "stickerSubmission",
  "sendMediaJob",
  "binaryContent",
  "mediaTicketUrl",
  "readArticle",
]);

/** One entry per SDK method: the calls that exercise it. */
const CALLS = {
  calls: (c) => c.calls(A, socketFactory).connect(),
  callSnapshot: (c) => c.callSnapshot(A),
  issueCallTicket: (c) => c.issueCallTicket(A, { socket: "control" }),
  status: (c) => c.status(),
  accounts: (c) => c.accounts(),
  account: (c) => c.account(A),
  ownProfile: (c) => [c.ownProfile(A), c.ownProfile(A, { refresh: true })],
  updateOwnProfile: (c) => c.updateOwnProfile(A, { nickname: "Alex" }),
  ownAvatar: (c) => c.ownAvatar(A),
  updateOwnAvatar: (c) => c.updateOwnAvatar(A, new Uint8Array([0xff, 0xd8, 0xff]), "image/jpeg"),
  ownCover: (c) => c.ownCover(A),
  updateOwnCover: (c) => c.updateOwnCover(A, new Uint8Array([0xff, 0xd8, 0xff]), { contentType: "image/jpeg", offset: 0 }),
  ownQrCode: (c) => [c.ownQrCode(A), c.ownQrCode(A, { style: "colorful" })],
  resetOwnQrCode: (c) => [c.resetOwnQrCode(A), c.resetOwnQrCode(A, { style: "classic" })],
  ownTextStatus: (c) => c.ownTextStatus(A),
  setOwnTextStatus: (c) => c.setOwnTextStatus(A, { iconId: "1011", text: "test", visibility: { kind: "only_me" } }, KEY),
  clearOwnTextStatus: (c) => c.clearOwnTextStatus(A),
  textStatusIcons: (c) => c.textStatusIcons(A),
  createAccount: (c) => c.createAccount("new"),
  removeAccount: (c) => c.removeAccount(A, A),
  updateAccount: (c) => c.updateAccount(A, { alias: "a" }),
  accountSettings: (c) => c.accountSettings(A),
  updateAccountSettings: (c) => c.updateAccountSettings(A, { autoDownloadMaxBytes: 0 }),
  capabilities: (c) => c.capabilities(A),
  connect: (c) => c.connect(A),
  sync: (c) => c.sync(A),
  prepareOfficialProfile: (c) => c.prepareOfficialProfile(),
  login: (c) => c.login(A),
  operation: (c) => c.operation(A, "op"),
  recallMessage: (c) => c.recallMessage(A, "m", "123", KEY),
  recallMessages: (c) => c.recallMessages(A, [{ messageId: "m", serverId: "123" }], KEY),
  pendingTransfers: (c) => c.pendingTransfers(A),
  actOnTransfer: (c) => [c.actOnTransfer(A, "m", "accept"), c.actOnTransfer(A, "m", "refuse")],
  redPacket: (c) => [c.redPacket(A, "m"), c.redPacket(A, "m", { detail: true, offset: 11, beforeTimestamp: "1733550000", limit: 11 })],
  clearMessageTranslation: (c) => c.clearMessageTranslation(A, "m"),
  translateMessage: (c) => c.translateMessage(A, "m", "en"),
  transcribeMessage: (c) => c.transcribeMessage(A, "m"),
  openRedPacket: (c) => c.openRedPacket(A, "m"),
  cancelOperation: (c) => c.cancelOperation(A, "op"),
  qr: (c) => c.qr(A, "op"),
  disconnect: (c) => c.disconnect(A),
  logoutLocal: (c) => c.logoutLocal(A),
  logout: (c) => c.logout(A, KEY),
  forgetCredentials: (c) => c.forgetCredentials(A, KEY, true),
  threads: (c) => c.threads(A),
  contacts: (c) => c.contacts(A),
  groups: (c) => c.groups(A),
  thread: (c) => c.thread(A, "t"),
  contact: (c) => c.contact(A, "u"),
  group: (c) => c.group(A, "g@chatroom"),
  groupMembers: (c) => c.groupMembers(A, "g@chatroom"),
  groupMember: (c) => c.groupMember(A, "g@chatroom", "u"),
  lookupContacts: (c) => c.lookupContacts(A, ["u"]),
  searchContacts: (c) => c.searchContacts(A, "q"),
  contactRequests: (c) => c.contactRequests(A),
  favorites: (c) => [c.favorites(A), c.favorites(A, { starred: true, limit: 20 })],
  favorite: (c) => c.favorite(A, 1),
  favoriteArticle: (c) => c.favoriteArticle(A, 1),
  favoriteChannelsMediaContent: (c) => c.favoriteChannelsMediaContent(A, 1, "thumb"),
  favoriteTags: (c) => c.favoriteTags(A),
  addFavorite: (c) => [
    c.addFavorite(A, { messageId: "m" }),
    c.addFavorite(A, { text: "t" }),
    c.addFavorite(A, { note: { text: "n" } }),
    c.addFavorite(A, {
      note: {
        blocks: [
          { kind: "text", text: "n" },
          { kind: "image", sourceId: "u" },
        ],
      },
    }),
  ],
  sendFavoriteNote: (c) => c.sendFavoriteNote(A, 1, "filehelper", KEY),
  deleteFavorite: (c) => c.deleteFavorite(A, 1),
  updateFavoriteTags: (c) => c.updateFavoriteTags(A, 1, { addTags: [] }),
  setFavoriteStarred: (c) => c.setFavoriteStarred(A, 1, true),
  editFavoriteNote: (c) => [
    c.editFavoriteNote(A, 1, "n"),
    c.editFavoriteNote(A, 1, {
      blocks: [
        { kind: "text", text: "n" },
        { kind: "existing", dataId: "d1" },
      ],
    }),
  ],
  renameFavoriteTag: (c) => c.renameFavoriteTag(A, 1, "n"),
  deleteFavoriteTag: (c) => c.deleteFavoriteTag(A, 1),
  contactRequest: (c) => c.contactRequest(A, "r"),
  sendContactRequest: (c) => c.sendContactRequest(A, {}, KEY),
  acceptContactRequest: (c) => c.acceptContactRequest(A, "r", "v1", KEY),
  updateContact: (c) => c.updateContact(A, "u", { remark: "r" }),
  contactRemarkImage: (c) => c.contactRemarkImage(A, "u"),
  setContactRemarkImage: (c) => c.setContactRemarkImage(A, "u", new Uint8Array([0xff, 0xd8, 0xff]), "image/jpeg"),
  removeContactRemarkImage: (c) => c.removeContactRemarkImage(A, "u"),
  deleteContactRequest: (c) => c.deleteContactRequest(A, "r", "v1"),
  removeContact: (c) => c.removeContact(A, "u"),
  contactMutationByKey: (c) => c.contactMutationByKey(A, KEY),
  createGroup: (c) => c.createGroup(A, { members: [] }, KEY),
  renameGroup: (c) => c.renameGroup(A, "g@chatroom", "n", KEY),
  leaveGroup: (c) => c.leaveGroup(A, "g@chatroom", KEY),
  addGroupMembers: (c) => c.addGroupMembers(A, "g@chatroom", ["u"], KEY),
  removeGroupMembers: (c) => c.removeGroupMembers(A, "g@chatroom", ["u"], KEY),
  setMyGroupName: (c) => c.setMyGroupName(A, "g@chatroom", "n"),
  clearGroupAnnouncement: (c) => c.clearGroupAnnouncement(A, "g@chatroom"),
  addGroupAdministrator: (c) => c.addGroupAdministrator(A, "g@chatroom", "m"),
  removeGroupAdministrator: (c) => c.removeGroupAdministrator(A, "g@chatroom", "m"),
  setGroupJoinApproval: (c) => c.setGroupJoinApproval(A, "g@chatroom", true),
  groupPins: (c) => c.groupPins(A, "g@chatroom"),
  pinGroupMessage: (c) => c.pinGroupMessage(A, "g@chatroom", "m"),
  unpinGroupMessage: (c) => c.unpinGroupMessage(A, "g@chatroom", 4),
  setThreadMuted: (c) => c.setThreadMuted(A, "t", true),
  setThreadPinned: (c) => c.setThreadPinned(A, "t", true),
  setThreadFolded: (c) => c.setThreadFolded(A, "t", true),
  setThreadTyping: (c) => [c.setThreadTyping(A, "t", true), c.setThreadTyping(A, "t", false, { mode: "recording" })],
  refreshAvatar: (c) => c.refreshAvatar(A, "u"),
  avatar: (c) => c.avatar(A, "u"),
  messageCardAvatar: (c) => c.messageCardAvatar(A, "m"),
  refreshContact: (c) => c.refreshContact(A, "u"),
  refreshGroup: (c) => c.refreshGroup(A, "g@chatroom"),
  refreshGroupMembers: (c) => c.refreshGroupMembers(A, "g@chatroom"),
  syncContacts: (c) => c.syncContacts(A),
  syncGroups: (c) => c.syncGroups(A),
  messages: (c) => c.messages(A, "t"),
  message: (c) => c.message(A, "m"),
  messageArticle: (c) => [c.messageArticle(A, "m"), c.messageArticle(A, "m", { item: 1 })],
  officialAccounts: (c) => c.officialAccounts(A, { kind: "subscription", limit: 10 }),
  officialAccount: (c) => c.officialAccount(A, "gh_demo"),
  refreshOfficialAccount: (c) => c.refreshOfficialAccount(A, "gh_demo"),
  officialAccountsFeed: (c) => c.officialAccountsFeed(A, { accountId: "gh_demo", search: "trail", limit: 10 }),
  searchOfficialAccounts: (c) => c.searchOfficialAccounts(A, "demo"),
  followOfficialAccount: (c) => c.followOfficialAccount(A, { id: "gh_demo" }, KEY),
  unfollowOfficialAccount: (c) => c.unfollowOfficialAccount(A, "gh_demo"),
  setOfficialAccountStarred: (c) => c.setOfficialAccountStarred(A, "gh_demo", true),
  officialAccountMenu: (c) => c.officialAccountMenu(A, "gh_demo"),
  clickOfficialAccountMenu: (c) => c.clickOfficialAccountMenu(A, "gh_demo", { buttonId: 10, key: "k_help" }, KEY),
  officialAccountNotices: (c) => c.officialAccountNotices(A, "gh_demo"),
  miniProgram: (c) => c.miniProgram(A, "wx0123456789abcdef"),
  miniProgramPackage: (c) => c.miniProgramPackage(A, "wx0123456789abcdef", 7),
  searchMessages: (c) => c.searchMessages(A, { query: "q" }),
  sendText: (c) => c.sendText(A, "t", "hi", KEY),
  send: (c) => c.send(A, "s"),
  messageReminders: (c) => c.messageReminders(A),
  addMessageReminder: (c) => c.addMessageReminder(A, {}),
  removeMessageReminder: (c) => c.removeMessageReminder(A, "1@nrid"),
  sendShare: (c) => c.sendShare(A, {}, KEY),
  sendContactCard: (c) => c.sendContactCard(A, {}, KEY),
  sendGroupNote: (c) => c.sendGroupNote(A, {}, KEY),
  sendLocation: (c) => c.sendLocation(A, {}, KEY),
  sendPat: (c) => c.sendPat(A, {}, KEY),
  forwardMessages: (c) => c.forwardMessages(A, {}, KEY),
  forwardByKey: (c) => c.forwardByKey(A, KEY),
  previewMessageDownload: (c) => c.previewMessageDownload(A, {}),
  createMessageDownload: (c) => c.createMessageDownload(A, {}),
  messageDownload: (c) => c.messageDownload(A, "d"),
  cancelMessageDownload: (c) => c.cancelMessageDownload(A, "d"),
  messageDownloadContentStream: (c) => c.messageDownloadContentStream(A, "d"),
  sendByKey: (c) => c.sendByKey(A, KEY),
  cancelSend: (c) => c.cancelSend(A, "s"),
  upload: (c) => c.upload(A, new Uint8Array([1]), "a.png"),
  releaseUpload: (c) => c.releaseUpload(A, "src"),
  stickerCollections: (c) => c.stickerCollections(A),
  stickerPacks: (c) => c.stickerPacks(A),
  stickerPack: (c) => c.stickerPack(A, "p"),
  stickerPackItems: (c) => c.stickerPackItems(A, "p"),
  stickerPackItem: (c) => c.stickerPackItem(A, "p", "s"),
  addStickerPack: (c) => c.addStickerPack(A, "p", KEY),
  removeStickerPack: (c) => c.removeStickerPack(A, "p", KEY),
  customStickers: (c) => c.customStickers(A),
  customSticker: (c) => c.customSticker(A, "s"),
  prepareSticker: (c) => c.prepareSticker(A, {}, KEY),
  addCustomSticker: (c) => c.addCustomSticker(A, {}, KEY),
  moveCustomSticker: (c) => c.moveCustomSticker(A, "s", { afterId: null }, REVISION, KEY),
  removeCustomSticker: (c) => c.removeCustomSticker(A, "s", REVISION, KEY),
  syncStickers: (c) => c.syncStickers(A, {}, KEY),
  downloadSticker: (c) => c.downloadSticker(A, {}, KEY),
  stickerPreparation: (c) => c.stickerPreparation(A, "p"),
  sendSticker: (c) => c.sendSticker(A, {}, KEY),
  sendMedia: (c) => c.sendMedia(A, {}, KEY),
  sendMediaBatch: (c) => c.sendMediaBatch(A, { threadId: "t", items: [] }, KEY),
  mediaAssets: (c) => c.mediaAssets(A, "m"),
  mediaAssetsBatch: (c) => c.mediaAssetsBatch(A, ["m"]),
  transferMedia: (c) => c.transferMedia(A, { messageId: "m" }),
  chatHistoryItemMedia: (c) => c.chatHistoryItemMedia(A, "m", "i"),
  transferChatHistoryItemMedia: (c) => c.transferChatHistoryItemMedia(A, "i", { messageId: "m" }),
  favoriteItemMedia: (c) => c.favoriteItemMedia(A, 1, "d"),
  transferFavoriteItemMedia: (c) => c.transferFavoriteItemMedia(A, 1, "d", { assetId: null, quality: "best" }),
  mediaAsset: (c) => c.mediaAsset(A, "x"),
  job: (c) => c.job(A, "j"),
  cancelJob: (c) => c.cancelJob(A, "j"),
  retryJob: (c) => [c.retryJob(A, "j"), c.retryJob(A, "j", { reuseCompletedUpload: true })],
  repairMediaWriteback: (c) => c.repairMediaWriteback(A),
  mediaContentStream: (c) => c.mediaContentStream(A, "x"),
  mediaContent: (c) => c.mediaContent(A, "x"),
  createMediaTicket: (c) => c.createMediaTicket(A, { kind: "asset", assetId: "x" }),
  markRead: (c) => c.markRead(A, "t", "v1"),
  markUnread: (c) => c.markUnread(A, "t"),
  events: (c) => c.events(A),
  ack: (c) => c.ack(A, "consumer", "5"),
  watch: (c) => c.watch(A).next(),
  health: (c) => c.health(),
  tokens: (c) => c.tokens(),
  issueToken: (c) => c.issueToken({ name: "n", accounts: [A], scopes: ["read"] }),
  revokeToken: (c) => c.revokeToken("1"),
  shutdownDaemon: (c) => c.shutdownDaemon({ pid: 1, serverId: "s", ownershipGeneration: "g" }),
  storageUsage: (c) => c.storageUsage(A),
  profileSchema: (c) => c.profileSchema(A),
  recoverProjection: (c) => c.recoverProjection(A),
  lookupGroup: (c) => c.lookupGroup(A, "g@chatroom", 3),
  setGroupRemark: (c) => c.setGroupRemark(A, "g@chatroom", ""),
  setGroupSavedToContacts: (c) => c.setGroupSavedToContacts(A, "g@chatroom", true),
  publishGroupAnnouncement: (c) => c.publishGroupAnnouncement(A, "g@chatroom", "Hike on Saturday", KEY),
  groupQrCode: (c) => c.groupQrCode(A, "g@chatroom"),
  messageImage: (c) => c.messageImage(A, "m", { quality: "thumbnail" }),
  contactLabels: (c) => c.contactLabels(A),
  refreshContactLabels: (c) => c.refreshContactLabels(A),
  createContactLabel: (c) => c.createContactLabel(A, "Friends"),
  renameContactLabel: (c) => c.renameContactLabel(A, 7, "Family"),
  deleteContactLabel: (c) => c.deleteContactLabel(A, 7),
  moments: (c) => c.moments(A, { author: "u", limit: 5 }),
  momentsStatus: (c) => c.momentsStatus(A),
  markMomentsRead: (c) => c.markMomentsRead(A, { upTo: 1_790_000_500 }),
  moment: (c) => c.moment(A, "123", { refresh: true }),
  momentArticle: (c) => c.momentArticle(A, "123"),
  momentMediaContent: (c) => c.momentMediaContent(A, "123", 0, { variant: "thumb" }),
  momentNotices: (c) => c.momentNotices(A, { unread: true, limit: 5 }),
  markMomentNoticesRead: (c) => c.markMomentNoticesRead(A),
  likeMoment: (c) => c.likeMoment(A, "123"),
  unlikeMoment: (c) => c.unlikeMoment(A, "123"),
  commentMoment: (c) => c.commentMoment(A, "123", { text: "Nice", replyTo: "9" }, KEY),
  deleteMomentComment: (c) => c.deleteMomentComment(A, "123", "9"),
  postMoment: (c) => c.postMoment(A, { content: { kind: "text", text: "hi" } }, KEY),
  setMomentPinned: (c) => c.setMomentPinned(A, "123", true),
  deleteMoment: (c) => c.deleteMoment(A, "123"),
};

/** The calls media socket is opened by `NativeCallMediaClient`, not a client method. */
const OTHER_CALLS = {
  "NativeCallMediaClient.connect": () =>
    new NativeCallMediaClient({ baseUrl: "http://127.0.0.1:1/", token: "t", accountId: A, webSocketFactory: socketFactory }, "call-1", {}).connect(),
};

let requests = [];
const sockets = [];
function socketFactory(url) {
  requests.push({ method: "GET", path: new URL(url).pathname });
  const socket = { send() {}, close() {}, readyState: 0 };
  sockets.push(socket);
  return socket;
}

function readRoutes() {
  const text = readFileSync(new URL("../../../interfaces/http/routes.txt", import.meta.url), "utf8");
  return text
    .split("\n")
    .filter((line) => line.startsWith("route "))
    .map((line) => {
      const [method, path] = line.slice("route ".length).split(" | ")[0].split(" ");
      const pattern = new RegExp(`^${path.replace(/\{[^}]+\}/g, "[^/]+")}$`);
      return { key: `${method} ${path}`, method, path, pattern, alias: line.includes("| deprecated alias") };
    });
}

/** The route a request reaches: of the matching routes, the one with the fewest parameters. */
function routeOf(routes, request) {
  const matches = routes.filter((route) => route.method === request.method && route.pattern.test(request.path));
  matches.sort((a, b) => a.path.split("{").length - b.path.split("{").length);
  return matches[0];
}

async function record(run) {
  requests = [];
  const client = new NativeWeChatClient({
    baseUrl: "http://127.0.0.1:1/",
    token: "t",
    fetch: async (url, init = {}) => {
      requests.push({ method: init.method ?? "GET", path: new URL(url).pathname });
      return new Response("{}", { status: 200, headers: { "content-type": "application/json" } });
    },
  });
  let result;
  try {
    result = run(client);
  } catch (error) {
    return { requests, error };
  }
  for (const socket of sockets.splice(0)) socket.onclose?.();
  await Promise.allSettled([result].flat());
  return { requests: requests.slice() };
}

test("every SDK method has an entry here", () => {
  const names = new Set();
  for (let proto = NativeWeChatClient.prototype; proto && proto !== Object.prototype; proto = Object.getPrototypeOf(proto))
    for (const name of Object.getOwnPropertyNames(proto)) if (!HELPERS.has(name)) names.add(name);
  const missing = [...names].filter((name) => !(name in CALLS));
  assert.deepEqual(missing, [], `Add these methods to CALLS in ${import.meta.url}, or to HELPERS if they make no request of their own`);
  const stale = Object.keys(CALLS).filter((name) => !names.has(name));
  assert.deepEqual(stale, [], "CALLS names methods the client no longer has");
});

test("every SDK method reaches a daemon route, and every route has an SDK method", async () => {
  const routes = readRoutes();
  const reached = new Set();
  const problems = [];
  for (const [name, run] of Object.entries({ ...CALLS, ...OTHER_CALLS })) {
    const outcome = await record(run);
    if (outcome.error) problems.push(`${name} threw before sending: ${outcome.error.message}`);
    else if (!outcome.requests.length) problems.push(`${name} sent no request`);
    for (const request of outcome.requests) {
      const route = routeOf(routes, request);
      if (!route) problems.push(`${name} sent ${request.method} ${request.path}, which is not a daemon route`);
      else reached.add(route.key);
    }
  }
  const unreached = routes.filter((route) => !route.alias && !reached.has(route.key) && !(route.key in NOT_IN_SDK)).map((route) => route.key);
  for (const key of unreached) problems.push(`${key} has no SDK method: add one to packages/shared, or list it in NOT_IN_SDK with the reason`);
  for (const key of Object.keys(NOT_IN_SDK))
    if (!routes.some((route) => route.key === key)) problems.push(`NOT_IN_SDK lists ${key}, which is not a daemon route`);
    else if (reached.has(key)) problems.push(`NOT_IN_SDK lists ${key}, but an SDK method reaches it`);
  assert.deepEqual(problems, []);
});
