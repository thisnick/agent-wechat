//! The time of a queued media or sticker send.
//!
//! A job can wait long after it was queued, for example until the account
//! reconnects, or be retried after a network failure. Its message gets the time
//! the job starts, as a queued text gets the time it is submitted.
use super::*;

impl SendPlan {
    /// Whether nothing was reserved, uploaded or submitted yet, so nothing
    /// depends on the message time. Upload keys and encoded voice notes may
    /// exist; they don't contain it.
    fn not_started(&self) -> bool {
        self.reservation.is_none()
            && self.uploaded_file.is_none()
            && self.uploaded_image.is_none()
            && self.uploaded_video.is_none()
            && self
                .voice
                .iter()
                .all(|note| note.status == send::VOICE_NOTE_PREPARED)
            && self.reuse_completed_upload.is_none()
    }

    /// Take `now` as the message time unless the send has started. The upload
    /// IDs of a large file contain the time, so they are made again. Returns
    /// whether the plan changed.
    pub(super) fn start_at(&mut self, now: u32, source_len: usize) -> Result<bool> {
        if self.created_at == now || !self.not_started() {
            return Ok(false);
        }
        self.created_at = now;
        self.file_upload_progress_id = None;
        initialize_file_upload_ids(self, source_len)?;
        Ok(true)
    }
}

impl Core {
    /// Give a send that has not started the current time.
    pub(super) fn start_send_now(
        &self,
        account: &str,
        id: &str,
        plan: &mut SendPlan,
        source_len: usize,
    ) -> Result<()> {
        if plan.start_at(wechat_protocol::wire::unix_time()?, source_len)? {
            self.save_send_plan(account, id, plan)?;
        }
        Ok(())
    }
}
