import type {
  ContactCardSendRequest,
  GroupNoteSendRequest,
  LocationSendRequest,
  NativeSendIntent,
  PatSendRequest,
  ShareSendRequest,
} from "./native.generated.js";
import { NativeRecallMethods } from "./native-recalls.ts";
import { id } from "./native-transport.ts";

type CardSendRequest = ShareSendRequest | ContactCardSendRequest | LocationSendRequest | GroupNoteSendRequest | PatSendRequest;

/** Sends whose whole request is one JSON body: cards, locations, Group Notes and pats. */
export class NativeCardSendMethods extends NativeRecallMethods {
  private sendCard(accountId: string, input: CardSendRequest, key: string, signal?: AbortSignal): Promise<NativeSendIntent> {
    if (!key || key.length > 200 || /[\u0000-\u001f\u007f]/.test(key)) throw new Error("An idempotency key is required");
    return this.request(`v1/accounts/${id(accountId)}/sends`, {
      method: "POST",
      headers: { "Idempotency-Key": key },
      body: JSON.stringify(input),
      signal,
    });
  }
  /** Send a link card or a music card to a conversation. */
  sendShare(accountId: string, input: ShareSendRequest, key: string, signal?: AbortSignal): Promise<NativeSendIntent> {
    return this.sendCard(accountId, input, key, signal);
  }
  /** Send a contact card (`"self"`, a contact ID, or an Official Account ID) to a conversation. */
  sendContactCard(accountId: string, input: ContactCardSendRequest, key: string, signal?: AbortSignal): Promise<NativeSendIntent> {
    return this.sendCard(accountId, input, key, signal);
  }
  /** Send a location pin to a conversation. It is a fixed point; coordinates are WGS-84 unless `coordinateSystem` says otherwise. */
  sendLocation(accountId: string, input: LocationSendRequest, key: string, signal?: AbortSignal): Promise<NativeSendIntent> {
    return this.sendCard(accountId, input, key, signal);
  }
  /** Start a Group Note (接龙) in a group, or add an entry to one with `joinMessageId`. */
  sendGroupNote(accountId: string, input: GroupNoteSendRequest, key: string, signal?: AbortSignal): Promise<NativeSendIntent> {
    return this.sendCard(accountId, input, key, signal);
  }
  /** Pat a member of a chat (拍一拍). `referenceMessageId` is the message whose sender is patted. */
  sendPat(accountId: string, input: PatSendRequest, key: string, signal?: AbortSignal): Promise<NativeSendIntent> {
    return this.sendCard(accountId, input, key, signal);
  }
}
