import type { NativeOperation } from "@agent-wechat/shared";

interface GroupRefreshClient {
  refreshGroup(accountId: string, groupId: string): Promise<NativeOperation>;
  refreshGroupMembers(accountId: string, groupId: string): Promise<NativeOperation>;
}

/**
 * Refresh a group's details and members, and return whether the members were
 * refreshed. `finished` waits for an operation and throws when it failed.
 */
export async function refreshGroupAndMembers(
  client: GroupRefreshClient,
  accountId: string,
  groupId: string,
  finished: (operation: NativeOperation) => Promise<NativeOperation | undefined>,
): Promise<boolean> {
  const done = await finished(await client.refreshGroup(accountId, groupId));
  if (!done) return false;
  const result = done.result as { membersRefreshed?: boolean } | null | undefined;
  if (result?.membersRefreshed !== undefined) return result.membersRefreshed;
  // A hub older than this field reads only the details.
  await finished(await client.refreshGroupMembers(accountId, groupId));
  return true;
}
