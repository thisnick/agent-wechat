import { NativeApiError } from "@agent-wechat/shared";
import { ContactCardSendError } from "./contact-card-helpers.ts";
import { FavoriteActionError } from "./favorites/favorites-helpers.ts";
import { ForwardError } from "./forward-helpers.ts";
import { t } from "./i18n.ts";
import { OfficialAccountActionError } from "./official-accounts/official-account-error.ts";
import { partialQuoteErrorMessages } from "./selection-quote.ts";
import { StickerJobError } from "./sticker-jobs.ts";

/**
 * True when a collection or feature route returned HTTP 404 without a daemon JSON error code
 * (`request_failed`), indicating an older agent-wechat hub that does not implement the route.
 * Only call this for collection or feature routes — never treat a per-item 404 as an older hub.
 */
export function isUnsupportedHubRoute(error: unknown): boolean {
  return error instanceof NativeApiError && error.status === 404 && error.code === "request_failed";
}

export function readableError(error: unknown): string {
  if (error instanceof StickerJobError) return error.message;
  if (error instanceof ContactCardSendError) return error.message;
  if (error instanceof ForwardError) return error.message;
  if (error instanceof FavoriteActionError) return error.message;
  if (error instanceof OfficialAccountActionError) return error.message;
  if (error instanceof NativeApiError)
    return (
      (
        {
          unauthorized: t("session.agentWechatHubAccessKey"),
          forbidden: t("session.accessKeyDoesnTAllow"),
          owner_token_required: t("session.ownerTokenRequired"),
          invalid_token_name: t("session.invalidTokenName"),
          invalid_token_accounts: t("session.invalidTokenAccounts"),
          invalid_token_scopes: t("session.invalidTokenScopes"),
          invalid_token_expiry: t("session.invalidTokenExpiry"),
          token_limit_reached: t("session.tokenLimitReached"),
          auth_required: t("session.signWechatAgain"),
          profile_busy: t("session.profileBusy"),
          operation_in_progress: t("session.profileHasOperationProgressWait"),
          account_sign_out_required: t("session.signOutBeforeRemovingProfile"),
          account_confirmation_mismatch: t("session.profileConfirmationDoesNotMatch"),
          read_state_conflict: t("session.conversationChangedRefreshTryAgain"),
          idempotency_conflict: t("session.sendKeyAlreadyUse"),
          idempotency_key_expired: t("session.sendReceiptExpired"),
          contact_not_found: t("session.contactCardNotFound"),
          unsupported_contact_card_target: t("session.contactCardUnsupported"),
          invalid_contact_card_request: t("session.contactCardInvalid"),
          invalid_forward_request: t("session.forwardInvalid"),
          forward_source_thread_mismatch: t("session.forwardSourceMismatch"),
          clawbot_send_unsupported: t("session.clawBotSendUnsupported"),
          unsupported_forward_message_type: t("session.forwardUnsupportedType"),
          unsupported_combine_message_type: t("session.forwardCombineUnsupported"),
          forward_disabled: t("session.forwardDisabled"),
          forward_media_unavailable: t("session.forwardMediaUnavailable"),
          forward_payload_too_large: t("session.forwardPayloadTooLarge"),
          message_recalled: t("session.forwardRecalled"),
          invalid_mentions: t("session.chooseMentionedMembersAgain"),
          invalid_mention_text: t("session.messageMentionPositionsInvalidEdit"),
          mentions_require_group: t("session.mentionsAvailableGroupsOnly"),
          mention_member_unavailable: t("session.mentionedMemberUnavailableRemoveMention"),
          mention_group_membership_unavailable: t("session.refreshGroupSMembersBefore"),
          mention_all_forbidden: t("session.canTMentionEveryoneGroup"),
          mention_all_permission_unavailable: t("session.groupPermissionsUnavailableRefreshGroup"),
          quote_mentions_unsupported: t("session.hubCannotCombineMentionsQuoted"),
          quote_target_unavailable: t("session.messageNoLongerAvailableQuote"),
          quote_target_mismatch: t("session.quotedMessageChangedSelectAgain"),
          quote_target_ambiguous: t("session.messageCannotIdentifiedReliablyChoose"),
          quote_content_unavailable: t("session.contentMessageCannotQuoted"),
          ...partialQuoteErrorMessages(),
          quote_sender_unavailable: t("session.senderMessageUnavailable"),
          unsupported_quote_send_kind: t("session.unsupportedQuoteSendKind"),
          unsupported_quote_type: t("session.messageTypeCannotQuotedYet"),
          invalid_quote_reference: t("session.selectMessageWantReplyAgain"),
          invalid_quote_request: t("session.selectMessageWantReplyAgain"),
          unsupported_simulator_operation: t("session.actionIsnTAvailableSimulator"),
          unsupported_application_media: t("session.messageDoesnTContainSupported"),
          unsupported_group_creation: t("session.groupCreationIsnTAvailable"),
          invalid_group_members: t("session.chooseDistinctContactsGroupCreation"),
          ordinary_contact_required: t("session.oneTheseContactsCannotAdded"),
          ordinary_thread_required: t("conversationRow.markUnreadUnsupported"),
          invalid_contact_input: t("session.invalidContactInput"),
          contact_remark_image_not_set: t("session.contactRemarkImageNotSet"),
          contact_remark_image_unavailable: t("session.contactRemarkImageUnavailable"),
          contact_remark_image_update_failed: t("session.contactRemarkImageUpdateFailed"),
          invalid_contact_remark_image: t("contactsUi.remarkImageFormatError"),
          image_size_limit: t("contactsUi.remarkImageFormatError"),
          ordinary_group_required: t("session.refreshGroupCheckStillMember"),
          group_contact_unavailable: t("session.refreshGroupBeforeChangingSettings"),
          group_state_incomplete: t("session.refreshGroupBeforeChangingSettings"),
          contact_snapshot_unavailable: t("session.refreshGroupBeforeChangingSettings"),
          group_qr_code_unavailable: t("session.groupQrUnavailable"),
          group_pin_rejected: t("groupPins.changeRejected"),
          group_pin_uncertain: t("groupPins.changeUncertain"),
          group_pin_not_found: t("groupPins.pinAlreadyRemoved"),
          group_pin_limit_reached: t("groupPins.limitReachedError"),
          group_pin_unsupported_message: t("groupPins.unsupportedMessage"),
          group_pins_unavailable: t("groupPins.loadUnavailable"),
          group_pin_id_invalid: t("groupPins.invalidPinId"),
          group_change_rejected: t("groupAdmin.changeRejected"),
          group_change_uncertain: t("groupAdmin.changeUncertain"),
          group_member_not_found: t("groupAdmin.memberNotFound"),
          invalid_group_operation: t("session.invalidGroupOperation"),
          operation_cannot_cancel: t("session.changeHasStartedCanNo"),
          invalid_group_text: t("session.useNameMost512Utf"),
          fold_requires_mute: t("threadFold.muteBeforeMinimizing"),
          thread_folding_unavailable: t("threadFold.unavailableRefreshCheck"),
          wecom_unpin_rejected: t("threadFold.wecomUnpinRejected"),
          pagination_cursor_expired: t("session.historyViewExpiredReopenConversation"),
          contact_label_name_empty: t("session.contactLabelNameEmpty"),
          contact_label_name_too_long: t("session.contactLabelNameTooLong"),
          contact_label_name_invalid_character: t("session.contactLabelNameInvalidChar"),
          contact_label_name_taken: t("session.contactLabelNameTaken"),
          contact_label_not_found: t("session.contactLabelNotFound"),
          contact_label_id_invalid: t("session.contactLabelInvalid"),
          contact_label_id_repeated: t("session.contactLabelInvalid"),
          wecom_contact_required: t("session.wecomContactRequired"),
          wecom_context_required: t("session.wecomContextRequired"),
          wecom_labels_unsupported: t("session.wecomLabelsUnsupported"),
          wecom_privacy_unsupported: t("session.wecomPrivacyUnsupported"),
          favorite_not_found: t("session.favoriteNotFound"),
          favorite_not_a_note: t("session.favoriteNotANote"),
          favorite_tag_not_found: t("session.favoriteTagNotFound"),
          favorite_change_rejected: t("session.favoriteChangeRejected"),
          favorite_change_uncertain: t("session.favoriteChangeUncertain"),
          favorite_details_failed: t("session.favoriteDetailsFailed"),
          favorite_details_incomplete: t("session.favoriteDetailsIncomplete"),
          favorite_media_unavailable: t("session.favoriteMediaUnavailable"),
          favorite_media_upload_failed: t("session.favoriteMediaUploadFailed"),
          favorite_note_conflict_unsaved: t("session.favoriteNoteConflictUnsaved"),
          favorites_security_check_required: t("session.favoritesSecurityCheckRequired"),
          invalid_favorite_tag: t("session.invalidFavoriteTag"),
          invalid_favorite_text: t("session.invalidFavoriteText"),
          invalid_favorite_type: t("session.invalidFavoriteType"),
          unsupported_favorite_message_type: t("session.unsupportedFavoriteMessageType"),
          unsupported_favorite_note: t("session.unsupportedFavoriteNote"),
          invalid_media_batch: t("session.invalidMediaBatch"),
          media_set_too_small: t("session.mediaSetTooSmall"),
          invalid_translation_language: t("session.invalidTranslationLanguage"),
          translation_not_needed: t("session.translationNotNeeded"),
          voice_transcript_required: t("session.voiceTranscriptRequired"),
          translation_text_required: t("session.translationTextRequired"),
          translation_text_too_long: t("session.translationTextTooLong"),
          translation_failed: t("session.translationFailed"),
          voice_message_required: t("session.voiceMessageRequired"),
          voice_audio_unavailable: t("session.voiceAudioUnavailable"),
          media_encoder_unavailable: t("session.mediaEncoderUnavailable"),
          voice_transcription_failed: t("session.voiceTranscriptionFailed"),
          voice_transcription_timeout: t("session.voiceTranscriptionTimeout"),
          invalid_reminder_id: t("session.invalidReminderId"),
          invalid_reminder_time: t("session.invalidReminderTime"),
          reminder_message_unsupported: t("session.reminderMessageUnsupported"),
          reminder_refused: t("session.reminderRefused"),
          reminder_uncertain: t("session.reminderUncertain"),
          invalid_recall_request: t("session.invalidRecallRequest"),
          invalid_recall_server_id: t("session.invalidRecallServerId"),
          recall_batch_mixed_chats: t("session.recallBatchMixedChats"),
          invalid_location_request: t("session.invalidLocationRequest"),
          invalid_mini_program_app: t("session.invalidMiniProgramApp"),
          mini_program_download_failed: t("session.miniProgramDownloadFailed"),
          mini_program_package_changed: t("session.miniProgramPackageChanged"),
          mini_program_package_invalid: t("session.miniProgramPackageInvalid"),
          mini_program_package_too_large: t("session.miniProgramPackageTooLarge"),
          mini_program_package_unavailable: t("session.miniProgramPackageUnavailable"),
          mini_program_rejected: t("session.miniProgramRejected"),
        } as Record<string, string>
      )[error.code] ?? t("session.agentWechatHubRequestFailed", { code: error.code })
    );
  return t("session.couldnTReachAgentWechat");
}
