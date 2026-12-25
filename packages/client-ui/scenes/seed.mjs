// Seeds a fresh simulator hub through the same HTTP API the UI uses and the
// simulator's control port. Everything a scene sees is created here, in a fixed
// order, on a simulator clock that only moves when a scene advances it.
import { join } from "node:path";
import { test } from "@playwright/test";
import { NativeWeChatClient } from "@agent-wechat/shared";
import { ACCOUNT, SPARE } from "./accounts.mjs";

export { ACCOUNT, SPARE };

const wait = (ms) => new Promise((done) => setTimeout(done, ms));

/**
 * Polls `read` until `done(value)` holds. Short intervals; fails instead of hanging. The
 * limit is generous because the hub's work queues for the CPU while other workers build
 * their worlds at the same time: signing in derives the profile's database keys, several
 * CPU-seconds, and each worker signs in when it starts, or restarts after a failure.
 */
async function until(what, read, done, timeoutMs = 60_000) {
  const deadline = Date.now() + timeoutMs;
  for (;;) {
    const value = await read();
    if (done(value)) return value;
    if (Date.now() > deadline) throw new Error(`Timed out waiting for ${what}`);
    await wait(50);
  }
}

/** What an account's status must show again after a restart before a restored world is ready. */
const RESTORED_FIELDS = ["authenticated", "connection", "incomingTransport", "contactSyncReady"];

/**
 * Worlds saved once per Playwright worker and restored for each scene that needs
 * them (see `snapshot`). `root` holds the copies; they are only valid for stacks on
 * the same data directory, which the scenes' worker fixture keeps fixed.
 */
export function templateStore(root) {
  return { root, saved: new Map() };
}

/**
 * What a scene's `setup` receives. `server` and `account` are the identifiers the
 * scene's route needs; the other members change the simulator. With `templates`,
 * `snapshot` reuses a world another scene in the same worker already built.
 */
export function seeder(stack, { templates } = {}) {
  const connect = () => new NativeWeChatClient({ baseUrl: stack.hub.endpoint, token: stack.hub.token });
  let client = connect();
  let keys = 0;
  const key = (purpose) => `scenes-${purpose}-${++keys}`;
  /** Each account's status fields that a restart resets until the hub has reconnected. */
  const accountStates = async () =>
    Object.fromEntries(
      await Promise.all(
        (await client.accounts()).items.map(async ({ id }) => {
          const status = await client.account(id);
          return [id, Object.fromEntries(RESTORED_FIELDS.map((field) => [field, status[field]]))];
        }),
      ),
    );
  const sim = {
    get client() {
      return client;
    },
    /** The hub's server ID, which a restored world brings with it. */
    get server() {
      return stack.hub.serverId;
    },
    account: ACCOUNT.id,
    /**
     * Builds a world with `seed` the first time a worker asks for `name`, then saves the
     * hub and simulator data. Every scene that asks, the first included, gets a copy of
     * that data on a restarted hub, once its accounts have reconnected as they were when
     * saved, so each sees the same state whichever ran first. Without `templates` (the
     * journeys), it just runs `seed`.
     */
    async snapshot(name, seed) {
      if (!templates) return seed(sim);
      let saved = templates.saved.get(name);
      if (!saved) {
        // Building a world runs several of the waits above in a row, inside this scene's
        // test. Give the test room for them, so a slow one fails with its own message
        // instead of the test's timeout.
        test.info().setTimeout(test.info().timeout + 120_000);
        const world = await seed(sim);
        const accounts = await accountStates();
        const dir = join(templates.root, name);
        await stack.save(dir);
        saved = { dir, from: stack.dataDir, world, accounts, keys, avatarInitials: [...sim.avatarInitials] };
        templates.saved.set(name, saved);
      }
      if (saved.from !== stack.dataDir) throw new Error(`World ${name} was saved from ${saved.from}, not ${stack.dataDir}`);
      await stack.restore(saved.dir);
      client = connect();
      keys = saved.keys;
      sim.avatarInitials.splice(0, sim.avatarInitials.length, ...saved.avatarInitials);
      const expected = JSON.stringify(saved.accounts);
      await until(
        `the restored accounts to reconnect (${expected})`,
        () => accountStates(),
        (states) => JSON.stringify(states) === expected,
      );
      return structuredClone(saved.world);
    },
    /** Creates an account on the hub without signing it in. */
    async addAccount(account) {
      await client.createAccount(account);
    },
    /** Signs an account in the way a person does: scan the QR code, then approve on the phone. */
    async signIn(account = ACCOUNT) {
      const operation = await client.login(account.id, { strategy: "auto", timeoutSeconds: 900, qrRefresh: { mode: "auto", maxRefreshes: 3 } }, key("login"));
      await until(
        "the sign-in QR code",
        () => client.operation(account.id, operation.id),
        (current) => current.result?.qrAvailable === true,
      );
      await stack.control({ op: "login", account: account.id, status: "scanned" });
      await stack.control({ op: "login", account: account.id, status: "approved" });
      await until(
        "sign-in to finish",
        () => client.operation(account.id, operation.id),
        (current) => current.state === "succeeded",
      );
      // Groups can only be created from contacts the hub has already synced.
      await until(
        "the contacts to sync",
        async () => (await client.contacts(account.id)).items.map((item) => item.id),
        (ids) => ["sim_mei", "sim_daniel"].every((id) => ids.includes(id)),
      );
    },
    /**
     * Avatars the hub has fetched and cached, as the initials the UI shows until the
     * image arrives. Fetching takes the hub a moment and the UI polls for it, so a
     * scene that shows contacts warms them first and the spec waits for the images.
     */
    avatarInitials: [],
    /** Has the hub fetch and cache the avatars of contacts, so the UI's first request for each succeeds. */
    async warmAvatars(usernames, initials) {
      for (const username of usernames) {
        const operation = await client.refreshAvatar(ACCOUNT.id, username);
        await until(
          `the avatar of ${username}`,
          () => client.operation(ACCOUNT.id, operation.id),
          (current) => current.state === "succeeded",
        );
        await client.avatar(ACCOUNT.id, username);
      }
      sim.avatarInitials.push(...initials);
    },
    /**
     * Has the hub download the photos of a conversation, as the UI would on opening it, so the
     * UI finds them cached. Until then it shows a placeholder and polls the download.
     */
    async warmPhotos(thread) {
      for (const message of await sim.messages(thread)) {
        if (message.type !== 3) continue;
        const { items } = await client.mediaAssets(ACCOUNT.id, message.id);
        for (const asset of items.filter((item) => item.state === "pending")) {
          const job = await client.transferMedia(ACCOUNT.id, { messageId: message.id, assetId: asset.id, quality: asset.variant });
          const done = await until(
            "the photo to download",
            () => client.job(ACCOUNT.id, job.id),
            (current) => ["available", "accepted", "failed", "cancelled", "needs_review", "partial", "expired", "unsupported"].includes(current.state),
          );
          if (done.state !== "available") throw new Error(`Photo download ${done.state}`);
        }
      }
    },
    /**
     * Waits until the hub has finished the downloads it starts by itself when media arrives
     * (assets it marks `autoDownloadAllowed`, within the account's size limit), so a scene
     * shows the media as it is shortly after receipt instead of racing those downloads.
     */
    async autoDownloaded(messageIds) {
      for (const id of messageIds)
        await until(
          `the automatic downloads of ${id}`,
          async () => (await client.mediaAssets(ACCOUNT.id, id)).items,
          (items) => !items.some((asset) => asset.autoDownloadAllowed && asset.state === "pending"),
        );
    },
    /**
     * Has the hub download the thumbnails of a forwarded chat history's images and videos, as
     * the viewer would on opening it, so the viewer finds them cached.
     */
    async warmChatHistory(messageId) {
      const message = await client.message(ACCOUNT.id, messageId);
      for (const item of message.chatHistory?.items ?? []) {
        if (!["image", "video"].includes(item.kind)) continue;
        const { items } = await client.chatHistoryItemMedia(ACCOUNT.id, messageId, item.id);
        for (const asset of items.filter((each) => each.variant === "thumbnail" && each.state === "pending")) {
          const job = await client.transferChatHistoryItemMedia(ACCOUNT.id, item.id, { messageId, assetId: asset.id, quality: asset.variant });
          const done = await until(
            "the thumbnail to download",
            () => client.job(ACCOUNT.id, job.id),
            (current) => ["available", "accepted", "failed", "cancelled", "needs_review", "partial", "expired", "unsupported"].includes(current.state),
          );
          if (done.state !== "available") throw new Error(`Thumbnail download ${done.state}`);
        }
      }
    },
    /** Moves the simulator clock, which stamps every message created afterwards. */
    advance: (seconds) => stack.control({ op: "advance", seconds }),
    /** Seeds synthetic followed Official Accounts, multi-article pushes, and a template card. */
    seedOfficialAccounts: (account = ACCOUNT) => stack.control({ op: "seed_official_accounts", account: account.id }),
    /**
     * Signs an account out on the hub only and keeps its saved sign-in, as
     * `wx auth logout --local` does. The next `auto` sign-in tries the saved one.
     */
    signOutLocally: (account = ACCOUNT) => client.logoutLocal(account.id),
    /**
     * Makes the simulator refuse the account's saved sign-ins with a synthetic
     * service `code`; `null` clears it. QR sign-ins still work.
     */
    refuseSavedLogin: (account, code) => stack.control({ op: "saved_login_fault", account: account.id, code }),
    /**
     * A message from a contact; `self` makes it a message from the account itself. In a
     * group, `sender` names the contact who speaks. Pass `replyTo` (and optionally
     * `partial`) to quote an earlier text message in the same conversation.
     */
    inbound: (peer, body, { self = false, notify = true, sender, replyTo, partial } = {}) =>
      stack.control({
        op: "inbound",
        account: ACCOUNT.id,
        peer,
        body,
        self_sent: self,
        notify,
        sender,
        ...(replyTo !== undefined ? { reply_to: replyTo } : {}),
        ...(partial !== undefined ? { partial } : {}),
      }),
    /**
     * An image, file, video, voice note, sticker, forwarded chat history (`chat_history`), Group
     * Note (`group_note`, then `group_note_joined` for its next copy) or Channels contact card
     * (`channels_card`) from a contact, or from `sender` in a group. `article_link` is a link to
     * an Official Account article the hub can read, `article_link_removed` and
     * `article_link_refused` are links it can't, and `web_link` links to another site.
     * `file_upload_notice` posts the
     * upload notice for the file fixture, and `uploaded_file` then posts that file, which replaces
     * the chat's latest notice.
     */
    media: (peer, kind, { sender, replyTo, self = false } = {}) =>
      stack.control({
        op: "receive_media",
        account: ACCOUNT.id,
        peer,
        kind,
        sender,
        ...(replyTo !== undefined ? { reply_to: replyTo } : {}),
        ...(self ? { self_sent: true } : {}),
      }),
    /**
     * Delivers a group of photos and/or videos sharing one `<groupinfo>` so the hub projects
     * them together as a media set. Returns `{ group_id, server_ids }`.
     */
    mediaGroup: (peer, items, { sender, groupId, count, self = false, replyTo } = {}) =>
      stack.control({
        op: "receive_media_group",
        account: ACCOUNT.id,
        peer,
        items: items.map((item) => (typeof item === "string" ? { kind: item } : item)),
        ...(sender !== undefined ? { sender } : {}),
        ...(groupId !== undefined ? { group_id: groupId } : {}),
        ...(count !== undefined ? { count } : {}),
        ...(self ? { self_sent: true } : {}),
        ...(replyTo !== undefined ? { reply_to: replyTo } : {}),
      }),
    /** Delivers an incoming recall notice targeting `serverId`, optionally with custom text. */
    recallMessage: (peer, serverId, { replacementText, sender } = {}) =>
      stack.control({
        op: "recall_message",
        account: ACCOUNT.id,
        peer,
        server_id: serverId,
        ...(replacementText !== undefined ? { replacement_text: replacementText } : {}),
        ...(sender !== undefined ? { sender } : {}),
      }),
    /** Creates a group and returns its conversation ID. */
    async createGroup(name, members) {
      const operation = await client.createGroup(ACCOUNT.id, { name, members }, key("group"));
      const done = await until(
        "the group to be created",
        () => client.operation(ACCOUNT.id, operation.id),
        (current) => ["succeeded", "failed", "rejected", "cancelled", "needs_review"].includes(current.state),
      );
      if (done.state !== "succeeded" || typeof done.result?.groupId !== "string")
        throw new Error(`Group creation ${done.state}: ${done.result?.code ?? "group result unavailable"}`);
      return done.result.groupId;
    },
    /** Waits until the hub lists the conversation with a message, since the hub learns of new messages by sync. */
    async settled(thread, minimum = 1) {
      return until(
        `${thread} to hold ${minimum} message(s)`,
        async () => (await client.messages(ACCOUNT.id, thread, { limit: 100 })).items,
        (items) => items.length >= minimum,
      );
    },
    /** Marks a conversation read on the hub, at the state the hub shows now. */
    async markRead(thread) {
      const { readStateVersion } = await client.thread(ACCOUNT.id, thread);
      await client.markRead(ACCOUNT.id, thread, readStateVersion);
    },
    /** Marks a conversation unread on another device of the account and waits for the hub to show it. */
    async markUnreadElsewhere(thread) {
      await stack.control({ op: "thread_unread", account: ACCOUNT.id, peer: thread });
      return until(
        `${thread} to be marked unread`,
        () => client.thread(ACCOUNT.id, thread),
        (current) => current.markedUnread === true,
      );
    },
    /** Messages of a conversation, oldest first. */
    async messages(thread) {
      const page = await client.messages(ACCOUNT.id, thread, { limit: 100 });
      return [...page.items].reverse();
    },
    /** Seed the synthetic WeCom contact (`sim_wecom@openim`) and wait until its company wording resolves. */
    async seedWecom(account = ACCOUNT) {
      await stack.control({ op: "seed_wecom", account: account.id });
      return until(
        "the WeCom contact and company wording to sync",
        async () => (await client.contacts(account.id)).items.find((item) => item.id === "sim_wecom@openim"),
        (contact) => Boolean(contact?.classification?.openIm?.wordings?.some((w) => w.text === "Acme Corp")),
      );
    },
    /** Create one contact label via the daemon and wait until the operation succeeds. */
    async createLabel(name, account = ACCOUNT) {
      const op = await client.createContactLabel(account.id, name);
      const done = await until(
        `contact label ${name}`,
        () => client.operation(account.id, op.id),
        (current) => ["succeeded", "failed", "cancelled", "needs_review"].includes(current.state),
      );
      if (done.state !== "succeeded" || !done.result?.label) throw new Error(`Create label ${name} ${done.state}`);
      return done.result.label;
    },
    /** Assign a contact's full label set and wait until contact sync reflects it. */
    async setContactLabels(contactId, labelIds, account = ACCOUNT) {
      const before = await client.contact(account.id, contactId);
      const op = await client.updateContact(account.id, contactId, { labelIds, expectedVersion: before.privacyVersion });
      const done = await until(
        `labels on ${contactId}`,
        () => client.operation(account.id, op.id),
        (current) => ["succeeded", "failed", "cancelled", "needs_review"].includes(current.state),
      );
      if (done.state !== "succeeded") throw new Error(`Set labels on ${contactId} ${done.state}`);
      await until(
        `synced labels on ${contactId}`,
        () => client.contact(account.id, contactId),
        (current) => labelIds.every((id) => (current.labels ?? []).some((ref) => ref.id === id)),
      );
    },
    /** Star or unstar a contact and wait until the contact reflects it. */
    async starContact(contactId, starred, account = ACCOUNT) {
      const before = await client.contact(account.id, contactId);
      const op = await client.updateContact(account.id, contactId, { starred, expectedVersion: before.privacyVersion });
      const done = await until(
        `star=${starred} on ${contactId}`,
        () => client.operation(account.id, op.id),
        (current) => ["succeeded", "failed", "cancelled", "needs_review"].includes(current.state),
      );
      if (done.state !== "succeeded") throw new Error(`Star ${contactId} ${done.state}`);
      await until(
        `starred=${starred} on ${contactId}`,
        () => client.contact(account.id, contactId),
        (current) => current.starred === starred,
      );
    },
    /** Populates synthetic Favorites items, tags and quota and waits for the hub to sync them. */
    async seedFavorites({ includeMedia = false } = {}) {
      const seeded = await stack.control({
        op: "seed_favorites",
        account: ACCOUNT.id,
        notify: true,
        ...(includeMedia ? { include_media: true } : {}),
      });
      const expectedItems = Array.isArray(seeded?.itemIds) ? seeded.itemIds.length : includeMedia ? 8 : 6;
      const expectedTags = Array.isArray(seeded?.tagIds) ? seeded.tagIds.length : 3;
      const page = await until(
        "seeded favorites to sync",
        () => client.favorites(ACCOUNT.id, { limit: 50 }),
        (current) => current.items.length >= expectedItems && current.items.every((item) => item.status === "complete") && current.usage !== null,
      );
      const tagList = await until(
        "seeded favorite tags to sync",
        () => client.favoriteTags(ACCOUNT.id),
        (current) => current.tags.length >= expectedTags,
      );
      return { items: page.items, tags: tagList.tags };
    },
    /** Publishes a synthetic Moments post (plain text, photos, video, or shared card) and returns its decimal ID. */
    async momentPost({ author, text = "", notify = true, location, media, share, contentStyle } = {}) {
      const result = await stack.control({
        op: "moment_post",
        account: ACCOUNT.id,
        ...(author ? { author } : {}),
        text,
        notify,
        ...(location ? { location } : {}),
        ...(media ? { media } : {}),
        ...(share ? { share } : {}),
        ...(contentStyle !== undefined ? { content_style: contentStyle } : {}),
      });
      return result.id;
    },
    /** Adds a contact's like, comment, threaded reply, or comment deletion to a Moments post. */
    async momentAction({ post, from, kind, text, comment, replyTo, imageCount, stickerCount, notify = true }) {
      return stack.control({
        op: "moment_action",
        account: ACCOUNT.id,
        post,
        from,
        kind,
        ...(text !== undefined ? { text } : {}),
        ...(comment !== undefined ? { comment } : {}),
        ...(replyTo !== undefined ? { reply_to: replyTo } : {}),
        ...(imageCount !== undefined ? { image_count: imageCount } : {}),
        ...(stickerCount !== undefined ? { sticker_count: stickerCount } : {}),
        notify,
      });
    },
    /** Sets the album visibility notice returned on the final page of `author`'s Moments album. */
    momentAlbumNotice: (author, notice) => stack.control({ op: "moment_album_notice", account: ACCOUNT.id, author, notice }),
    /** Waits until Moments sync has projected at least `minimum` notices into the profile. */
    async momentNoticesSettled(minimum = 1) {
      return until(
        `at least ${minimum} Moments notice(s) to sync`,
        async () => (await client.momentNotices(ACCOUNT.id, { limit: Math.max(minimum, 20) })).items,
        (items) => items.length >= minimum,
      );
    },
    /** Waits until Moments sync has recorded `expectedMomentId` in `SnsTopItem_1`. */
    async momentFeedSettled(expectedMomentId) {
      return until(
        `Moments feed indicator to reach ${expectedMomentId}`,
        () => client.momentsStatus(ACCOUNT.id),
        (status) => status.feed?.latestMomentId === expectedMomentId,
      );
    },
    /** Likes a Moments post as the signed-in account through the hub API. */
    likeMoment: (postId) => client.likeMoment(ACCOUNT.id, postId),
    /** Comments on a Moments post as the signed-in account through the hub API and waits until committed. */
    async commentMoment(postId, text, replyTo) {
      const op = await client.commentMoment(ACCOUNT.id, postId, { text, ...(replyTo ? { replyTo } : {}) }, key("moment-comment"));
      const done = await until(
        "the Moments comment to commit",
        () => client.operation(ACCOUNT.id, op.id),
        (current) => ["succeeded", "failed", "rejected", "cancelled", "needs_review"].includes(current.state),
      );
      if (done.state !== "succeeded") throw new Error(`Moment comment ${done.state}`);
      return done.result?.commentId ?? null;
    },
  };
  return sim;
}
