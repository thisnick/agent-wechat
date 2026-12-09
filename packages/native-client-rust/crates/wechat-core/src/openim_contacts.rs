//! WeCom (OpenIM) records converted into the rows Linux 4.1.13.26 writes: a
//! contact (command 400 or a CGI 881 reply), a group (command 403 or a CGI 407
//! reply) and one application's company labels (CGI 453).
use wechat_profile::{
    OpenImChatroomRow, OpenImContactRow, OpenImCustomInfoData, OpenImExtData, OpenImResourceRows,
    OpenImWordingRow,
};
use wechat_protocol::openim::{OpenImChatroomRecord, OpenImContactRecord, OpenImResource};

/// The `contact` row Linux's `ConvertOpenIMContactToContact` builds from one
/// record. Record fields 7, 18, 19 and 20 are not stored for WeCom contacts.
pub(crate) fn contact_row(record: &OpenImContactRecord) -> OpenImContactRow {
    OpenImContactRow {
        username: record.username.clone(),
        local_type: record.local_type(),
        flag: record.flag,
        nick_name: record.nickname.clone(),
        remark: record.remark.clone(),
        big_head_url: record.large_avatar_url.clone(),
        small_head_url: record.small_avatar_url.clone(),
        pin_yin_initial: record.nickname_initials.clone(),
        quan_pin: record.nickname_pinyin.clone(),
        remark_pin_yin_initial: record.remark_initials.clone(),
        remark_quan_pin: record.remark_pinyin.clone(),
        ext: OpenImExtData {
            app_id: record.app_id.clone(),
            desc_wording_id: record.desc_wording_id.clone(),
            antispam_ticket: record.antispam_ticket.clone(),
            custom_info: record
                .custom_info
                .as_ref()
                .map(|info| OpenImCustomInfoData {
                    visible: info.visible,
                    detail: info.detail.clone(),
                }),
            sex: record.sex,
            ext_flag: record.ext_flag,
            finder_username: record.finder_username.clone(),
        },
    }
}

/// The group row `ConvertOpenIMChatRoomContactToContact` builds. The record's
/// application ID is dropped, as Linux drops it for `local_type` 1 and 2.
pub(crate) fn chatroom_row(record: &OpenImChatroomRecord) -> OpenImChatroomRow {
    OpenImChatroomRow {
        username: record.username.clone(),
        local_type: record.local_type(),
        flag: record.flag,
        ext_flag: record.ext_flag,
        nick_name: record.nickname.clone(),
        big_head_url: record.large_avatar_url.clone(),
        small_head_url: record.small_avatar_url.clone(),
        pin_yin_initial: record.nickname_initials.clone(),
        quan_pin: record.nickname_pinyin.clone(),
    }
}

/// The rows one CGI 453 reply writes: `openim_wording` from field 4,
/// `openim_appid` from field 2 with field 3's account type, and
/// `openim_acct_type` from field 3, each `ext_buffer` as Linux stores it.
pub(crate) fn resource_rows(
    lang_id: u32,
    app_id: &str,
    resource: &OpenImResource,
    update_time: i64,
) -> OpenImResourceRows {
    let account_type_id = resource
        .account_type
        .as_ref()
        .map(|kind| kind.id.clone())
        .unwrap_or_default();
    OpenImResourceRows {
        lang_id,
        app_id: app_id.to_owned(),
        update_time,
        wordings: resource
            .wordings
            .iter()
            .map(|wording| OpenImWordingRow {
                wording_id: wording.id.clone(),
                wording: wording.text.clone(),
                pinyin: wording.pinyin.clone(),
                quan_pin: wording.quan_pin.clone(),
            })
            .collect(),
        app: resource
            .app
            .as_ref()
            .map(|app| (account_type_id.clone(), app.raw.clone())),
        account_type: resource
            .account_type
            .as_ref()
            .map(|kind| (kind.id.clone(), kind.raw.clone())),
    }
}
