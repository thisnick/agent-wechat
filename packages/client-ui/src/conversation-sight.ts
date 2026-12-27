/**
 * Whether someone can see the selected conversation. Opening an account, reconnecting and
 * refreshing reload that conversation on their own, and may only mark it read when it is seen.
 */
export class ConversationSight {
  /** The UI sets this; without one, the selected conversation counts as seen. */
  isSeen: () => boolean = () => true;
  /** The conversation the last reload left unread because it wasn't seen. */
  leftUnread: string | null = null;

  /** Whether loading `threadId` must leave it unread. */
  leavesUnread(threadId: string, automatic = false): boolean {
    this.leftUnread = automatic && !this.isSeen() ? threadId : null;
    return this.leftUnread !== null;
  }
}
