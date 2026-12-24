//! Save what an interactive request read from WeChat, as a refresh would.
use super::*;

impl Core {
    /// Save a group's member list read from version 0. `revision` is the
    /// group's saved revision from before the request.
    pub(in crate::runtime) fn save_live_roster(
        &self,
        account: &str,
        raw: Vec<u8>,
        value: RoomRoster,
        revision: Option<Vec<u8>>,
    ) -> Result<()> {
        let complete = value.full_member_ids.is_some();
        self.save_live(
            account,
            ReceiptBody::Roster {
                reply: MetadataReply { value, raw },
                complete,
                profile_revision: revision,
            },
        )
    }

    /// Save the reply to an exact lookup of the `requested` contacts.
    pub(in crate::runtime) fn save_live_contacts(
        &self,
        account: &str,
        requested: Vec<String>,
        raw: Vec<u8>,
        value: ContactLookup,
    ) -> Result<()> {
        let reply = MetadataReply { value, raw };
        self.save_live(account, ReceiptBody::Contacts { requested, reply })
    }

    fn save_live(&self, account: &str, body: ReceiptBody) -> Result<()> {
        let id = self.stage_metadata_body(account, body)?;
        self.apply_metadata_receipt(account, &id, false)?;
        Ok(())
    }
}
