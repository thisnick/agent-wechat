//! Schema check for the official tables supported writers may change.
use crate::*;
use rusqlite::Connection;

/// Fail unless `table` is a supported writable table whose columns,
/// indexes and triggers match the known official layout.
pub(crate) fn check_known_table(c: &Connection, table: &str) -> Result<()> {
    let relative = match table {
        "contact"
        | "biz_info"
        | "chat_room"
        | "chat_room_info_detail"
        | "chatroom_member"
        | "name2id"
        | "contact_label"
        | "openim_wording"
        | "openim_appid"
        | "openim_acct_type" => "contact/contact.db",
        "SessionTable"
        | "SessionUnreadListTable_1"
        | "SessionUnreadStatTable_1"
        | "SessionDeleteTable" => "session/session.db",
        "MessageResourceInfo" | "MessageResourceDetail" | "ChatName2Id" | "SenderName2Id" => {
            "message/message_resource.db"
        }
        "VoiceInfo" => "message/media_0.db",
        "image_hardlink_info_v4"
        | "file_hardlink_info_v4"
        | "video_hardlink_info_v4"
        | "dir2id"
        | "db_info" => "hardlink/hardlink.db",
        "head_image" => "head_image/head_image.db",
        _ => return Err(ProfileError::WritesUnsupported),
    };
    crate::schema::check_layout_tables(c, relative, &[table])
}
