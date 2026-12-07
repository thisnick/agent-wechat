//! Async [`NativeClient`] operations for OpenIM resources/sync and group extensions.

use crate::transport::MaybeSend;
use crate::{
    decode_group_mutation, decode_group_qr_code, decode_set_group_announcement,
    group_qr_code_request, group_remark_oplog_request, group_save_to_contacts_oplog_request,
    openim, set_group_announcement_request, ContactRecord, GroupMutationReply, GroupQrCode,
    NativeClient, OpenImContactDetail, OpenImResourceWording, OpenImSyncPage,
};
use anyhow::Result;
use std::borrow::Cow;

impl NativeClient {
    /// Read one exact OpenIM contact's extended profile details (app ID, wording ID,
    /// gender, and custom enterprise fields).
    pub async fn lookup_openim_contact_detail(
        &self,
        username: &str,
        room: Option<&str>,
        ticket: Option<&str>,
    ) -> Result<OpenImContactDetail> {
        let raw = self
            .lookup_openim_contact_raw(username, room, ticket)
            .await?;
        openim::decode_contact_detail(&raw, username)
    }

    /// Look up OpenIM organization/enterprise wording strings via CGI 453
    /// (`/cgi-bin/micromsg-bin/getopenimresource`).
    pub async fn lookup_openim_resource(
        &self,
        language: &str,
        app_id: &str,
        wording_ids: &[&str],
    ) -> Result<OpenImResourceWording> {
        self.lookup_openim_resource_guarded(language, app_id, wording_ids, || Ok(()))
            .await
    }

    /// Guarded variant of [`Self::lookup_openim_resource`].
    pub async fn lookup_openim_resource_guarded<F>(
        &self,
        language: &str,
        app_id: &str,
        wording_ids: &[&str],
        before_submit: F,
    ) -> Result<OpenImResourceWording>
    where
        F: FnOnce() -> Result<()> + MaybeSend + 'static,
    {
        let body = openim::resource_request(language, app_id, wording_ids)?;
        self.account_single_rpc_guarded(
            move |_| {
                Ok((
                    openim::RESOURCE_CGI,
                    Cow::Borrowed(openim::RESOURCE_PATH),
                    body,
                ))
            },
            |_, raw| openim::decode_resource_response(&raw),
            before_submit,
        )
        .await
    }

    /// Sync one page of OpenIM contacts via CGI 15031 (`/cgi-bin/micromsg-bin/openimcontactsync`).
    pub async fn sync_openim_contacts(
        &self,
        cursor: &[u8],
        message_cursor: &[u8],
        continuation: bool,
    ) -> Result<OpenImSyncPage> {
        self.sync_openim_contacts_guarded(cursor, message_cursor, continuation, || Ok(()))
            .await
    }

    /// Guarded variant of [`Self::sync_openim_contacts`].
    pub async fn sync_openim_contacts_guarded<F>(
        &self,
        cursor: &[u8],
        message_cursor: &[u8],
        continuation: bool,
        before_submit: F,
    ) -> Result<OpenImSyncPage>
    where
        F: FnOnce() -> Result<()> + MaybeSend + 'static,
    {
        let cursor = cursor.to_vec();
        let message_cursor = message_cursor.to_vec();
        self.account_single_rpc_guarded(
            move |state| {
                Ok((
                    openim::CONTACT_SYNC_CGI,
                    Cow::Borrowed(openim::CONTACT_SYNC_PATH),
                    openim::contact_sync_request(state, &cursor, &message_cursor, continuation)?,
                ))
            },
            |_, raw| openim::decode_contact_sync_response(&raw),
            before_submit,
        )
        .await
    }

    /// Sync one page of OpenIM contacts via legacy CGI 810 (`/cgi-bin/micromsg-bin/openimsync`).
    pub async fn sync_openim_legacy(&self, selector: u32, cursor: &[u8]) -> Result<OpenImSyncPage> {
        self.sync_openim_legacy_guarded(selector, cursor, || Ok(()))
            .await
    }

    /// Guarded variant of [`Self::sync_openim_legacy`].
    pub async fn sync_openim_legacy_guarded<F>(
        &self,
        selector: u32,
        cursor: &[u8],
        before_submit: F,
    ) -> Result<OpenImSyncPage>
    where
        F: FnOnce() -> Result<()> + MaybeSend + 'static,
    {
        let cursor = cursor.to_vec();
        self.account_single_rpc_guarded(
            move |state| {
                Ok((
                    openim::LEGACY_SYNC_CGI,
                    Cow::Borrowed(openim::LEGACY_SYNC_PATH),
                    openim::legacy_sync_request(state, selector, &cursor)?,
                ))
            },
            |_, raw| openim::decode_legacy_sync_response(&raw),
            before_submit,
        )
        .await
    }

    /// Fetch a `@chatroom` group's QR code via CGI 168 (`/cgi-bin/micromsg-bin/getqrcode`).
    pub async fn group_qr_code(&self, group_id: &str, style: u32) -> Result<GroupQrCode> {
        self.group_qr_code_guarded(group_id, style, || Ok(())).await
    }

    /// Guarded variant of [`Self::group_qr_code`].
    pub async fn group_qr_code_guarded<F>(
        &self,
        group_id: &str,
        style: u32,
        before_submit: F,
    ) -> Result<GroupQrCode>
    where
        F: FnOnce() -> Result<()> + MaybeSend + 'static,
    {
        let group_id = group_id.to_owned();
        self.account_single_rpc_guarded(
            move |state| {
                Ok((
                    168,
                    Cow::Borrowed("/cgi-bin/micromsg-bin/getqrcode"),
                    group_qr_code_request(state, &group_id, style)?,
                ))
            },
            |_, raw| decode_group_qr_code(&raw),
            before_submit,
        )
        .await
    }

    /// Set a `@chatroom` group's announcement via CGI 993
    /// (`/cgi-bin/micromsg-bin/setchatroomannouncement`), returning the service code.
    pub async fn set_group_announcement(&self, group_id: &str, announcement: &str) -> Result<i32> {
        self.set_group_announcement_guarded(group_id, announcement, || Ok(()))
            .await
    }

    /// Guarded variant of [`Self::set_group_announcement`].
    pub async fn set_group_announcement_guarded<F>(
        &self,
        group_id: &str,
        announcement: &str,
        before_submit: F,
    ) -> Result<i32>
    where
        F: FnOnce() -> Result<()> + MaybeSend + 'static,
    {
        let group_id = group_id.to_owned();
        let announcement = announcement.to_owned();
        self.account_single_rpc_guarded(
            move |state| {
                Ok((
                    993,
                    Cow::Borrowed("/cgi-bin/micromsg-bin/setchatroomannouncement"),
                    set_group_announcement_request(state, &group_id, &announcement)?,
                ))
            },
            |_, raw| decode_set_group_announcement(&raw),
            before_submit,
        )
        .await
    }

    /// Update a `@chatroom` group's local remark via oplog2 (`ModContact` CGI 681).
    pub async fn set_group_remark(
        &self,
        record: &ContactRecord,
        remark: &str,
    ) -> Result<GroupMutationReply> {
        self.set_group_remark_guarded(record, remark, || Ok(()))
            .await
    }

    /// Guarded variant of [`Self::set_group_remark`].
    pub async fn set_group_remark_guarded<F>(
        &self,
        record: &ContactRecord,
        remark: &str,
        before_submit: F,
    ) -> Result<GroupMutationReply>
    where
        F: FnOnce() -> Result<()> + MaybeSend + 'static,
    {
        let rpc = group_remark_oplog_request(record, remark)?;
        let expected = rpc.clone();
        self.account_single_rpc_guarded(
            move |_| Ok((rpc.cgi, Cow::Owned(rpc.path), rpc.body)),
            move |_, raw| decode_group_mutation(&expected, &raw, &[]),
            before_submit,
        )
        .await
    }

    /// Toggle whether a `@chatroom` group is saved to contacts via oplog2 (`ModContact` CGI 681).
    pub async fn set_group_save_to_contacts(
        &self,
        record: &ContactRecord,
        saved: bool,
    ) -> Result<GroupMutationReply> {
        self.set_group_save_to_contacts_guarded(record, saved, || Ok(()))
            .await
    }

    /// Guarded variant of [`Self::set_group_save_to_contacts`].
    pub async fn set_group_save_to_contacts_guarded<F>(
        &self,
        record: &ContactRecord,
        saved: bool,
        before_submit: F,
    ) -> Result<GroupMutationReply>
    where
        F: FnOnce() -> Result<()> + MaybeSend + 'static,
    {
        let rpc = group_save_to_contacts_oplog_request(record, saved)?;
        let expected = rpc.clone();
        self.account_single_rpc_guarded(
            move |_| Ok((rpc.cgi, Cow::Owned(rpc.path), rpc.body)),
            move |_, raw| decode_group_mutation(&expected, &raw, &[]),
            before_submit,
        )
        .await
    }
}
