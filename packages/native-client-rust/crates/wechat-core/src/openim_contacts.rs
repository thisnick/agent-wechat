//! WeCom (OpenIM) contacts: the one conversion Linux 4.1.13.26 applies to a
//! contact record (command 400 or a CGI 881 reply) before replacing the row.
use wechat_profile::{OpenImContactRow, OpenImCustomInfoData, OpenImExtData};
use wechat_protocol::openim::OpenImContactRecord;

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
