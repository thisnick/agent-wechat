//! Account-owned extended OpenIM Kefu and chatroom administration RPCs.
use super::*;
use crate::openim;

impl NativeClient {
    /// Look up an OpenIM customer-service contact (`getopenimkefucontact`, CGI 4010).
    pub async fn get_openim_kefu_contact(
        &self,
        kf_username: &str,
        scene: u32,
    ) -> Result<openim::OpenImKefuContactDetail> {
        let req = openim::kefu_contact_request(kf_username, scene)?;
        let expected = kf_username.to_owned();
        let raw = self.contact_rpc_raw(&req).await?;
        openim::decode_kefu_contact(&raw, &expected)
    }

    /// Fetch detailed OpenIM chatroom member records (`getopenimchatroommemberdetail`, CGI 942).
    pub async fn get_openim_chatroom_member_detail(
        &self,
        room: &str,
        client_version: u32,
    ) -> Result<Vec<openim::OpenImChatRoomMemberSummary>> {
        let req = openim::chatroom_member_detail_request(room, client_version)?;
        let raw = self.contact_rpc_raw(&req).await?;
        openim::decode_chatroom_member_detail(&raw)
    }

    /// Fetch an OpenIM chatroom invite QR code (`getopenimchatroomqrcode`, CGI 890).
    pub async fn get_openim_chatroom_qrcode(
        &self,
        room: &str,
    ) -> Result<openim::OpenImChatRoomQrCode> {
        let req = openim::chatroom_qrcode_request(room)?;
        let raw = self.contact_rpc_raw(&req).await?;
        openim::decode_chatroom_qrcode(&raw)
    }

    /// Revoke an OpenIM chatroom invite QR code (`revokeopenimchatroomqrcode`, CGI 772).
    pub async fn revoke_openim_chatroom_qrcode(&self, room: &str, qrcode: &str) -> Result<()> {
        let req = openim::revoke_chatroom_qrcode_request(room, qrcode)?;
        let raw = self.contact_rpc_raw(&req).await?;
        openim::decode_chatroom_mutation_ok(&raw)
    }

    /// Add members to an OpenIM chatroom (`addopenimchatroommember`, CGI 814).
    pub async fn add_openim_chatroom_members(
        &self,
        room: &str,
        members: &[String],
        desc: Option<&str>,
    ) -> Result<Option<String>> {
        let req = openim::add_chatroom_member_request(room, members, desc)?;
        let raw = self.contact_rpc_raw(&req).await?;
        openim::decode_add_chatroom_member(&raw)
    }

    /// Remove members from an OpenIM chatroom (`delopenimchatroommember`, CGI 943).
    pub async fn del_openim_chatroom_members(&self, room: &str, members: &[String]) -> Result<()> {
        let req = openim::del_chatroom_member_request(room, members)?;
        let raw = self.contact_rpc_raw(&req).await?;
        openim::decode_chatroom_mutation_ok(&raw)
    }

    /// Add or remove OpenIM chatroom administrators (`addopenimchatroomadmin` / `delopenimchatroomadmin`).
    pub async fn set_openim_chatroom_admins(
        &self,
        room: &str,
        members: &[String],
        add: bool,
    ) -> Result<()> {
        let req = openim::set_chatroom_admin_request(room, members, add)?;
        let raw = self.contact_rpc_raw(&req).await?;
        openim::decode_chatroom_mutation_ok(&raw)
    }

    /// Transfer ownership of an OpenIM chatroom (`modopenimchatroomowner`, CGI 811).
    pub async fn mod_openim_chatroom_owner(&self, room: &str, new_owner: &str) -> Result<()> {
        let req = openim::mod_chatroom_owner_request(room, new_owner)?;
        let raw = self.contact_rpc_raw(&req).await?;
        openim::decode_chatroom_mutation_ok(&raw)
    }

    /// Approve pending invitations into an OpenIM chatroom (`approveaddopenimchatroommember`, CGI 941).
    pub async fn approve_openim_chatroom_invite(
        &self,
        room: &str,
        inviter: &str,
        members: &[String],
        ticket: &str,
    ) -> Result<()> {
        let req = openim::approve_chatroom_invite_request(room, inviter, members, ticket)?;
        let raw = self.contact_rpc_raw(&req).await?;
        openim::decode_chatroom_mutation_ok(&raw)
    }

    /// Query upgrade eligibility for an associate chatroom (`getassociatechatroommanageinfo`, CGI 3553).
    pub async fn get_associate_chatroom_manage_info(
        &self,
        room: &str,
    ) -> Result<openim::AssociateChatRoomManageInfo> {
        let req = openim::associate_chatroom_manage_info_request(room)?;
        let raw = self.contact_rpc_raw(&req).await?;
        openim::decode_associate_chatroom_manage_info(&raw)
    }

    /// Upgrade an associate chatroom (`upgradeassociatechatroom`, CGI 3927).
    pub async fn upgrade_associate_chatroom(
        &self,
        room: &str,
        ticket: Option<&str>,
    ) -> Result<Option<String>> {
        let req = openim::upgrade_associate_chatroom_request(room, ticket)?;
        let raw = self.contact_rpc_raw(&req).await?;
        openim::decode_upgrade_associate_chatroom(&raw)
    }

    /// Upgrade a standard chatroom (`upgradechatroom`, CGI 482).
    pub async fn upgrade_chatroom(&self, room: &str) -> Result<Option<String>> {
        let room = room.to_owned();
        self.account_single_rpc(
            move |state| {
                let req = openim::upgrade_chatroom_request(state, &room)?;
                Ok((req.cgi, Cow::Owned(req.path), req.body))
            },
            |_, raw| openim::decode_upgrade_chatroom(&raw),
        )
        .await
    }
}
