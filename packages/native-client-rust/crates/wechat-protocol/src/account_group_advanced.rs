//! Account-owned advanced group management RPCs.
use super::*;
use crate::group_advanced as ga;

impl NativeClient {
    /// Pin or unpin a message in a chatroom (`chatroomtopmsg`, CGI 11965).
    pub async fn set_chatroom_top_msg(&self, input: &ga::ChatRoomTopMsgInput) -> Result<u32> {
        let input = input.clone();
        self.account_single_rpc(
            move |state| {
                Ok((
                    ga::CHATROOM_TOP_MSG_CGI,
                    Cow::Borrowed(ga::CHATROOM_TOP_MSG_PATH),
                    ga::encode_chatroom_top_msg(state, &input)?,
                ))
            },
            |_, raw| ga::decode_chatroom_top_msg(&raw),
        )
        .await
    }

    /// Fetch pinned message details (`chatroomtopmsggetdetail`, CGI 5168).
    pub async fn get_chatroom_top_msg_detail(
        &self,
        room: &str,
        top_ids: &[u32],
    ) -> Result<Vec<ga::ChatRoomTopMsgSummary>> {
        let room = room.to_owned();
        let top_ids = top_ids.to_vec();
        self.account_single_rpc(
            move |state| {
                Ok((
                    ga::CHATROOM_TOP_MSG_DETAIL_CGI,
                    Cow::Borrowed(ga::CHATROOM_TOP_MSG_DETAIL_PATH),
                    ga::encode_chatroom_top_msg_detail(state, &room, &top_ids)?,
                ))
            },
            |_, raw| ga::decode_chatroom_top_msg_detail(&raw),
        )
        .await
    }

    /// Fetch chatroom announcement, tools, status flags, and pinned messages (`getchatroominfodetail`, CGI 223).
    pub async fn get_chatroom_info_detail(&self, room: &str) -> Result<ga::ChatRoomInfoDetail> {
        let room = room.to_owned();
        self.account_single_rpc(
            move |state| {
                Ok((
                    ga::CHATROOM_INFO_DETAIL_CGI,
                    Cow::Borrowed(ga::CHATROOM_INFO_DETAIL_PATH),
                    ga::encode_chatroom_info_detail(state, &room)?,
                ))
            },
            |_, raw| ga::decode_chatroom_info_detail(&raw),
        )
        .await
    }

    /// Promote members to chatroom admin (`addchatroomadmin`, CGI 889).
    pub async fn add_chatroom_admins(&self, room: &str, usernames: &[String]) -> Result<()> {
        let (room, usernames) = (room.to_owned(), usernames.to_vec());
        self.account_single_rpc(
            move |state| {
                Ok((
                    ga::ADD_CHATROOM_ADMIN_CGI,
                    Cow::Borrowed(ga::ADD_CHATROOM_ADMIN_PATH),
                    ga::encode_chatroom_admin_op(state, &room, &usernames)?,
                ))
            },
            |_, raw| ga::decode_simple_group_response(&raw),
        )
        .await
    }

    /// Remove chatroom admin privileges from members (`delchatroomadmin`, CGI 259).
    pub async fn remove_chatroom_admins(&self, room: &str, usernames: &[String]) -> Result<()> {
        let (room, usernames) = (room.to_owned(), usernames.to_vec());
        self.account_single_rpc(
            move |state| {
                Ok((
                    ga::DEL_CHATROOM_ADMIN_CGI,
                    Cow::Borrowed(ga::DEL_CHATROOM_ADMIN_PATH),
                    ga::encode_chatroom_admin_op(state, &room, &usernames)?,
                ))
            },
            |_, raw| ga::decode_simple_group_response(&raw),
        )
        .await
    }

    /// Transfer chatroom ownership (`transferchatroomowner`, CGI 990).
    pub async fn transfer_chatroom_owner(&self, room: &str, new_owner: &str) -> Result<()> {
        let (room, new_owner) = (room.to_owned(), new_owner.to_owned());
        self.account_single_rpc(
            move |state| {
                Ok((
                    ga::TRANSFER_CHATROOM_OWNER_CGI,
                    Cow::Borrowed(ga::TRANSFER_CHATROOM_OWNER_PATH),
                    ga::encode_transfer_owner(state, &room, &new_owner)?,
                ))
            },
            |_, raw| ga::decode_simple_group_response(&raw),
        )
        .await
    }

    /// Toggle group join approval verification via `oplog` (CGI 681, cmdId 66).
    pub async fn set_chatroom_access_verify(
        &self,
        room: &str,
        require_approval: bool,
    ) -> Result<()> {
        let body = ga::encode_mod_chatroom_access_verify(room, require_approval)?;
        self.account_single_rpc(
            move |_| Ok((ga::OPLOG_CGI, Cow::Borrowed(ga::OPLOG_PATH), body)),
            |_, raw| ga::decode_group_oplog_response(&raw),
        )
        .await
    }

    /// Toggle whether only admins may edit the group topic via `oplog` (CGI 681, cmdId 76).
    pub async fn set_chatroom_only_admin_topic(&self, room: &str, enabled: bool) -> Result<()> {
        let body = ga::encode_mod_only_admin_topic_oplog(room, enabled)?;
        self.account_single_rpc(
            move |_| Ok((ga::OPLOG_CGI, Cow::Borrowed(ga::OPLOG_PATH), body)),
            |_, raw| ga::decode_group_oplog_response(&raw),
        )
        .await
    }

    /// Create, update, or clear a chatroom to-do item (`roomtoolsaltertodo`, CGI 3618).
    pub async fn alter_chatroom_todo(&self, req: &ga::RoomTodoAlterRequest) -> Result<()> {
        let req = req.clone();
        self.account_single_rpc(
            move |state| {
                Ok((
                    ga::ROOM_TOOLS_ALTER_TODO_CGI,
                    Cow::Borrowed(ga::ROOM_TOOLS_ALTER_TODO_PATH),
                    ga::encode_room_tools_alter_todo_request(state, &req)?,
                ))
            },
            |_, raw| ga::decode_simple_group_response(&raw),
        )
        .await
    }

    /// Acknowledge a chatroom to-do item (`roomtoolsreplytodo`, CGI 3854).
    pub async fn reply_chatroom_todo(
        &self,
        room: &str,
        todo_id: &str,
        creator: Option<&str>,
    ) -> Result<()> {
        let (room, todo_id, creator) = (
            room.to_owned(),
            todo_id.to_owned(),
            creator.map(str::to_owned),
        );
        self.account_single_rpc(
            move |state| {
                Ok((
                    ga::ROOM_TOOLS_REPLY_TODO_CGI,
                    Cow::Borrowed(ga::ROOM_TOOLS_REPLY_TODO_PATH),
                    ga::encode_room_tools_reply_todo_request(
                        state,
                        &room,
                        &todo_id,
                        creator.as_deref(),
                    )?,
                ))
            },
            |_, raw| ga::decode_simple_group_response(&raw),
        )
        .await
    }

    /// Replace the watched members list for a chatroom (`alterchatroomwatchmembers`, CGI 447).
    pub async fn alter_chatroom_watch_members(
        &self,
        room: &str,
        usernames: &[String],
    ) -> Result<()> {
        let (room, usernames) = (room.to_owned(), usernames.to_vec());
        self.account_single_rpc(
            move |state| {
                Ok((
                    ga::ALTER_WATCH_MEMBERS_CGI,
                    Cow::Borrowed(ga::ALTER_WATCH_MEMBERS_PATH),
                    ga::encode_alter_watch_members_request(state, &room, &usernames)?,
                ))
            },
            |_, raw| ga::decode_simple_group_response(&raw),
        )
        .await
    }

    /// Approve a pending group invitation (`approveaddchatroommember`, CGI 774).
    pub async fn approve_chatroom_member(
        &self,
        room: &str,
        ticket: &str,
        target_username: &str,
    ) -> Result<()> {
        let (room, ticket, target) = (
            room.to_owned(),
            ticket.to_owned(),
            target_username.to_owned(),
        );
        self.account_single_rpc(
            move |state| {
                Ok((
                    ga::APPROVE_CHATROOM_MEMBER_CGI,
                    Cow::Borrowed(ga::APPROVE_CHATROOM_MEMBER_PATH),
                    ga::encode_approve_chatroom_member_request(state, &room, &ticket, &target)?,
                ))
            },
            |_, raw| ga::decode_simple_group_response(&raw),
        )
        .await
    }

    /// Revoke an active group invite QR code (`revokechatroomqrcode`, CGI 700).
    pub async fn revoke_chatroom_qrcode(&self, room: &str, qrcode: &str) -> Result<()> {
        let (room, qrcode) = (room.to_owned(), qrcode.to_owned());
        self.account_single_rpc(
            move |state| {
                Ok((
                    ga::REVOKE_CHATROOM_QRCODE_CGI,
                    Cow::Borrowed(ga::REVOKE_CHATROOM_QRCODE_PATH),
                    ga::encode_revoke_chatroom_qrcode_request(state, &room, &qrcode)?,
                ))
            },
            |_, raw| ga::decode_simple_group_response(&raw),
        )
        .await
    }

    /// Query, join, or exit a face-to-face group (`mmfacingcreatechatroom`, CGI 653).
    pub async fn facing_create_chatroom(
        &self,
        req: &ga::FacingChatRoomRequest,
    ) -> Result<ga::FacingChatRoomReply> {
        let req = req.clone();
        self.account_single_rpc(
            move |state| {
                Ok((
                    ga::FACING_CREATE_CHATROOM_CGI,
                    Cow::Borrowed(ga::FACING_CREATE_CHATROOM_PATH),
                    ga::encode_facing_chatroom_request(state, &req)?,
                ))
            },
            |_, raw| ga::decode_facing_chatroom_response(&raw),
        )
        .await
    }
}
