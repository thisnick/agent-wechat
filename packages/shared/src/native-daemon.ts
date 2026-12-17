import type { NativeAccessTokenList, NativeIssuedAccessToken, NativeRevokedAccessToken, NativeStatus, StorageUsage, TokenRequest } from "./native.generated.js";
import { id, NativeTransport } from "./native-transport.ts";

/** Daemon administration: health, API tokens, shutdown and an account's stored records. */
export class NativeDaemonMethods extends NativeTransport {
  /** Report that the daemon is running. The daemon answers this without checking the token. */
  async health(): Promise<{ status: string }> {
    const response = await this.response("health");
    return JSON.parse(new TextDecoder().decode(await this.readBounded(response, 64 * 1024)));
  }
  /** List the API tokens that have been issued, without their secret values. Needs the owner token. */
  tokens(signal?: AbortSignal): Promise<NativeAccessTokenList> {
    return this.request("v1/tokens", { signal });
  }
  /** Create an API token limited to chosen accounts and scopes. The secret value is returned only here. Needs the owner token. */
  issueToken(input: TokenRequest): Promise<NativeIssuedAccessToken> {
    return this.request("v1/tokens", { method: "POST", body: JSON.stringify(input) });
  }
  /** Revoke an API token so it stops working. `revoked` is false when no token has the ID. Needs the owner token. */
  revokeToken(tokenId: string): Promise<NativeRevokedAccessToken> {
    return this.request(`v1/tokens/${id(tokenId)}`, { method: "DELETE" });
  }
  /**
   * Stop the daemon. Pass the status this client read: the daemon stops only when its process ID,
   * server ID and ownership generation still match, so a stale caller cannot stop a newer daemon.
   * Needs the owner token.
   */
  shutdownDaemon(status: Pick<NativeStatus, "pid" | "serverId" | "ownershipGeneration">): Promise<{ state: string; logout: boolean }> {
    const { pid, serverId, ownershipGeneration } = status;
    return this.request("v1/daemon/shutdown", { method: "POST", body: JSON.stringify({ pid, serverId, ownershipGeneration }) });
  }
  /** Size of the account's control database and counts of pending, blocked or needs-review work. */
  storageUsage(accountId: string, signal?: AbortSignal): Promise<StorageUsage> {
    return this.request(`v1/accounts/${id(accountId)}/storage`, { signal });
  }
  /** Describe the layout of the account's saved WeChat profile. */
  profileSchema(accountId: string, signal?: AbortSignal): Promise<Record<string, unknown>> {
    return this.request(`v1/accounts/${id(accountId)}/schema`, { signal });
  }
  /** Repair the account profile from records the daemon already holds. It never resends messages or starts transfers. */
  recoverProjection(accountId: string): Promise<Record<string, unknown>> {
    return this.request(`v1/accounts/${id(accountId)}/projection/recover`, { method: "POST", body: "{}" });
  }
}
