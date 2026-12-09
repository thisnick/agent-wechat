// Moments activity for the soak (soak.mjs), against the simulator's synthetic
// Moments. Contacts like and comment on the account's post, and delete their
// comments; these reach the hub through the Moments sync, which a Moments
// notice (push selector 0x100) starts. The account likes, unlikes, comments on
// and deletes its comment on a contact's post through the API.
//
// The checks compare what the hub asked the simulator for (its requests by
// `op`) with what the soak did, as counts:
// - one Moments sync per notice;
// - one single-post read per notice whose sync brought likes or comments (the
//   hub reads each such post before it writes the notices), plus one the first
//   time the account reacts to a post it has not stored, and at most one more
//   per crash (a reply staged before a crash is applied again);
// - one request per like, unlike, comment and comment deletion;
// - no Moments sync with a key behind one the simulator already returned,
//   which a key the hub lost or failed to merge would send.
// - one post and one feed read per post the account publishes (the hub reads
//   the feed's first page after a post), and one deletion and one album read
//   per post it deletes (the album's first page after a deletion);
// - no request at all to read a post the account deleted: the hub answers
//   from its deletion record.
import assert from "node:assert/strict";

/** What the hub may ask the simulator for: request op → expected count. */
export function emptyExpected() {
  return {
    moments_sync: 0,
    moments_post: 0,
    moments_like: 0,
    moments_unlike: 0,
    moments_comment: 0,
    moments_delete_comment: 0,
    moments_publish: 0,
    moments_feed: 0,
    moments_delete: 0,
    moments_album: 0,
  };
}

/**
 * The differences between the simulator's request counts and the expected
 * ones, and its Moments counts (`{ notices, repeats }`), as messages naming the
 * request and its counts. Post reads may exceed the expected count by up to
 * `crashes`.
 */
export function findings(requests, moments, expected, crashes = 0) {
  const out = [];
  for (const [op, want] of Object.entries(expected)) {
    const got = requests[op] ?? 0;
    const allowed = op === "moments_post" ? crashes : 0;
    if (got < want || got > want + allowed)
      out.push(`${op}: ${got} requests, expected ${want}${allowed ? ` (up to ${want + allowed} after ${crashes} crashes)` : ""}`);
  }
  if ((moments?.notices ?? 0) !== expected.moments_sync)
    out.push(`Moments notices: the simulator raised ${moments?.notices ?? 0}, the soak ${expected.moments_sync}`);
  if ((moments?.repeats ?? 0) > 0) out.push(`Moments syncs with a key behind one already returned: ${moments.repeats}`);
  return out;
}

export class MomentsActivity {
  /**
   * `client()` returns the current hub client, `control(input)` sends a
   * simulator control, `requests()` returns the simulator's request counts by
   * op, and `finishOperation(label, operation)` waits for an operation to
   * succeed.
   */
  constructor({ client, control, requests, waitFor, finishOperation, account, peers, seed }) {
    Object.assign(this, { client, control, requests, waitFor, finishOperation, account, peers, seed });
    // Steps that were two operations, not yet counted by the soak.
    this.extraOperations = 0;
    this.expected = emptyExpected();
    // Posts the hub has stored, so reacting to them reads nothing.
    this.stored = new Set();
    // Contacts' comments still listed: { post, id, from }.
    this.comments = [];
    this.liked = new Set();
  }

  /** Publishes the account's post and a contact's; the first notice brings both. */
  async setup() {
    const quiet = { op: "moment_post", account: this.account, notify: false };
    this.own = (await this.control({ ...quiet, text: `Soak own post ${this.seed}` })).id;
    this.theirs = (await this.control({ ...quiet, author: this.peers[0], text: `Soak contact post ${this.seed}` })).id;
  }

  /**
   * One round's Moments steps. The first two rounds run each kind in a fixed
   * order; later rounds vary them with `random`.
   */
  steps(index, fixed, random) {
    const steps = [() => this.contactActions(index, fixed, random)];
    if (fixed || random() < 0.5) steps.push(() => this.likeAndUnlike());
    if (fixed || random() < 0.5) steps.push(() => this.commentAndDelete(index));
    if (fixed || random() < 0.5) steps.push(() => this.postAndDelete(index));
    return steps;
  }

  /** Operations beyond one per step since the last call. */
  takeExtraOperations() {
    const extra = this.extraOperations;
    this.extraOperations = 0;
    return extra;
  }

  // Contacts act on the account's post and one notice starts the sync; waits
  // until the notices list shows the new likes and comments and no longer
  // shows the deleted comments.
  async contactActions(index, fixed, random) {
    const actions = [];
    const comments = fixed ? 1 : 1 + Math.floor(random() * 2);
    for (let i = 0; i < comments; i++) actions.push({ from: this.peers[(index + i) % 2], kind: "comment", text: `Soak moment ${this.seed}.${index}.${i}` });
    // Each contact likes once, in the fixed rounds.
    const liker = fixed ? this.peers[(index + 1) % 2] : undefined;
    if (liker && !this.liked.has(liker)) actions.push({ from: liker, kind: "like" });
    const deleted = (fixed ? index === 1 : random() < 0.5) ? this.comments.shift() : undefined;
    if (deleted) actions.push({ from: deleted.from, kind: "delete_comment", comment: Number(deleted.id) });
    const added = [];
    for (const [i, action] of actions.entries()) {
      const reply = await this.control({ op: "moment_action", account: this.account, post: this.own, notify: i === actions.length - 1, ...action });
      if (action.kind === "comment") added.push({ post: this.own, id: String(reply.commentId), from: action.from });
      if (action.kind === "like") this.liked.add(action.from);
    }
    this.expected.moments_sync += 1;
    this.expected.moments_post += 1;
    this.stored.add(this.own);
    const likers = [...this.liked];
    await this.waitFor(
      `Moments notices after round ${index}`,
      async () => {
        const page = await this.client().momentNotices(this.account, { limit: 100 });
        const listed = (kind, test) => page.items.some((n) => n.kind === kind && n.momentId === this.own && test(n));
        return (
          added.every((c) => listed("comment", (n) => n.commentId === c.id && n.from === c.from)) &&
          likers.every((from) => listed("like", (n) => n.from === from)) &&
          !(deleted && listed("comment", (n) => n.commentId === deleted.id))
        );
      },
      60000,
    );
    this.comments.push(...added);
  }

  // A post the account has not stored is read before its first reaction.
  readFirst(post) {
    if (this.stored.has(post)) return;
    this.expected.moments_post += 1;
    this.stored.add(post);
  }

  async likeAndUnlike() {
    this.readFirst(this.theirs);
    const liked = await this.client().likeMoment(this.account, this.theirs);
    this.expected.moments_like += 1;
    assert.ok(liked.likedByMe, `like missing from the post: ${JSON.stringify(liked.likes)}`);
    const unliked = await this.client().unlikeMoment(this.account, this.theirs);
    this.expected.moments_unlike += 1;
    assert.ok(!unliked.likedByMe, "like still on the post after unliking");
  }

  async commentAndDelete(index) {
    this.readFirst(this.theirs);
    const text = `Soak comment ${this.seed}.${index}`;
    const key = `soak-moment-comment-${this.seed}-${index}`;
    const operation = await this.finishOperation("Moments comment", await this.client().commentMoment(this.account, this.theirs, { text }, key));
    this.expected.moments_comment += 1;
    const id = operation.result.commentId;
    assert.ok(id, `comment operation without a comment ID: ${JSON.stringify(operation.result)}`);
    const after = await this.client().deleteMomentComment(this.account, this.theirs, id);
    this.expected.moments_delete_comment += 1;
    assert.ok(!after.comments.some((comment) => comment.id === id), "comment still on the post after deleting it");
  }

  // Posts a text Moment only this account sees, then deletes it, and reads it
  // back as deleted without the hub asking the simulator.
  async postAndDelete(index) {
    const content = { kind: "text", text: `Soak moment ${this.seed}.${index}` };
    const key = `soak-moment-${this.seed}-${index}`;
    const posted = await this.finishOperation("Moments post", await this.client().postMoment(this.account, { content, visibility: { kind: "only_me" } }, key));
    this.expected.moments_publish += 1;
    this.expected.moments_feed += 1;
    const momentId = posted.result.momentId;
    assert.ok(momentId, `Moments post without an ID: ${JSON.stringify(posted.result)}`);
    const deleted = await this.client().deleteMoment(this.account, momentId);
    this.expected.moments_delete += 1;
    this.expected.moments_album += 1;
    assert.equal(deleted.profileError, null, `Moments delete: ${JSON.stringify(deleted)}`);
    const asked = async () => Object.entries(await this.requests()).filter(([op]) => op.startsWith("moments_"));
    const before = await asked();
    assert.equal((await this.client().moment(this.account, momentId)).deleted, true, "a deleted Moment reads as deleted");
    assert.deepEqual(await asked(), before, "reading a deleted Moment asked the simulator");
    this.extraOperations += 1;
  }
}
