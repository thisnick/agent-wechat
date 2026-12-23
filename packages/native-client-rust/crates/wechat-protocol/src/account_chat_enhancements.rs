//! Account-owned message reminders, batch recall, force-push, and mass-send RPCs.
use super::*;
use crate::chat_enhancements as ce;

impl NativeClient {
    /// Create a scheduled message reminder (`setmsgremind`, CGI 525).
    pub async fn set_msg_remind(&self, req: &ce::SetMsgRemindRequest) -> Result<Option<String>> {
        let req = req.clone();
        self.account_single_rpc(
            move |state| {
                Ok((
                    ce::SET_MSG_REMIND_CGI,
                    Cow::Borrowed(ce::SET_MSG_REMIND_PATH),
                    ce::encode_set_msg_remind(state, &req)?,
                ))
            },
            |_, raw| ce::decode_set_msg_remind(&raw),
        )
        .await
    }

    /// List scheduled message reminders (`getremind`, CGI 866).
    pub async fn get_msg_reminds(&self, offset: u32, limit: u32) -> Result<Vec<ce::MsgRemindItem>> {
        self.account_single_rpc(
            move |state| {
                Ok((
                    ce::GET_REMIND_CGI,
                    Cow::Borrowed(ce::GET_REMIND_PATH),
                    ce::encode_get_remind(state, offset, limit)?,
                ))
            },
            |_, raw| ce::decode_get_remind(&raw),
        )
        .await
    }

    /// Clear all scheduled message reminders (`clearremind`, CGI 7295).
    pub async fn clear_msg_reminds(&self) -> Result<()> {
        self.account_single_rpc(
            move |state| {
                Ok((
                    ce::CLEAR_REMIND_CGI,
                    Cow::Borrowed(ce::CLEAR_REMIND_PATH),
                    ce::encode_clear_remind(state)?,
                ))
            },
            |_, raw| ce::decode_message_action_ok(&raw),
        )
        .await
    }

    /// Batch-recall messages (`batchrevokemsg`, CGI 24609).
    pub async fn batch_revoke_msgs(
        &self,
        chat_name: &str,
        msg_ids: &[u64],
        now_secs: u64,
    ) -> Result<u32> {
        let (chat_name, msg_ids) = (chat_name.to_owned(), msg_ids.to_vec());
        self.account_single_rpc(
            move |state| {
                Ok((
                    ce::BATCH_REVOKE_MSG_CGI,
                    Cow::Borrowed(ce::BATCH_REVOKE_MSG_PATH),
                    ce::encode_batch_revoke_msg(state, &chat_name, &msg_ids, now_secs)?,
                ))
            },
            |_, raw| ce::decode_batch_revoke_msg(&raw),
        )
        .await
    }

    /// List active force-push alerts (`getforcepush`, CGI 691).
    pub async fn get_force_push_list(&self) -> Result<Vec<ce::ForcePushItem>> {
        self.account_single_rpc(
            move |state| {
                Ok((
                    ce::GET_FORCE_PUSH_CGI,
                    Cow::Borrowed(ce::GET_FORCE_PUSH_PATH),
                    ce::encode_get_force_push(state)?,
                ))
            },
            |_, raw| ce::decode_get_force_push(&raw),
        )
        .await
    }

    /// Add a force-push alert via `oplog` (CGI 681, cmdId 213).
    pub async fn add_force_push(
        &self,
        force_push_id: &str,
        duration_secs: i32,
        desc: Option<&str>,
    ) -> Result<()> {
        let body = ce::encode_add_force_push_oplog(force_push_id, duration_secs, desc)?;
        self.account_single_rpc(
            move |_| Ok((ce::OPLOG_CGI, Cow::Borrowed(ce::OPLOG_PATH), body)),
            |_, raw| ce::decode_message_action_oplog_ok(&raw),
        )
        .await
    }

    /// Remove a force-push alert via `oplog` (CGI 681, cmdId 214).
    pub async fn remove_force_push(&self, force_push_id: &str) -> Result<()> {
        let body = ce::encode_del_force_push_oplog(force_push_id)?;
        self.account_single_rpc(
            move |_| Ok((ce::OPLOG_CGI, Cow::Borrowed(ce::OPLOG_PATH), body)),
            |_, raw| ce::decode_message_action_oplog_ok(&raw),
        )
        .await
    }

    /// Upload and submit one `masssend` (CGI 193) chunk.
    pub async fn send_mass_chunk(&self, req: &ce::MassSendChunkRequest) -> Result<Option<u64>> {
        let req = req.clone();
        self.account_single_rpc(
            move |state| {
                Ok((
                    ce::MASS_SEND_CGI,
                    Cow::Borrowed(ce::MASS_SEND_PATH),
                    ce::encode_mass_send_chunk(state, &req)?,
                ))
            },
            |_, raw| ce::decode_mass_send(&raw),
        )
        .await
    }
}
