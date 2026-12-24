//! Account-owned external device management and login confirmation RPCs.
use super::*;
use crate::ext_devices as ed;

impl NativeClient {
    /// List currently online external devices (`getonlineinfo`, CGI 526).
    pub async fn get_online_info(&self, language: &str) -> Result<ed::OnlineDevicesReply> {
        let language = language.to_owned();
        self.account_single_rpc(
            move |state| {
                Ok((
                    ed::GET_ONLINE_INFO_CGI,
                    Cow::Borrowed(ed::GET_ONLINE_INFO_PATH),
                    ed::encode_get_online_info(state, &language)?,
                ))
            },
            |_, raw| ed::decode_get_online_info(&raw),
        )
        .await
    }

    /// Fetch details for a specific linked device (`getextdeviceinfo`, CGI 17692).
    pub async fn get_ext_device_info(&self, uuid: &str) -> Result<ed::ExtDeviceDetailInfo> {
        let uuid = uuid.to_owned();
        self.account_single_rpc(
            move |state| {
                Ok((
                    ed::GET_EXT_DEVICE_INFO_CGI,
                    Cow::Borrowed(ed::GET_EXT_DEVICE_INFO_PATH),
                    ed::encode_get_ext_device_info(state, &uuid)?,
                ))
            },
            |_, raw| ed::decode_get_ext_device_info(&raw),
        )
        .await
    }

    /// Log out a linked desktop or web session (`logoutwebwx`, CGI 281).
    pub async fn logout_ext_device(
        &self,
        device_type: u32,
        client_version: u32,
        uuid: Option<&str>,
    ) -> Result<()> {
        let uuid = uuid.map(str::to_owned);
        self.account_single_rpc(
            move |state| {
                Ok((
                    ed::LOGOUT_WEB_WX_CGI,
                    Cow::Borrowed(ed::LOGOUT_WEB_WX_PATH),
                    ed::encode_logout_ext_device(
                        state,
                        device_type,
                        client_version,
                        uuid.as_deref(),
                    )?,
                ))
            },
            |_, raw| ed::decode_ext_device_ok(&raw),
        )
        .await
    }

    /// Lock or unlock a linked desktop session (`extdevicecontrol`, CGI 792).
    pub async fn control_ext_device_lock(
        &self,
        lock: bool,
        device_type: u32,
        uuid: Option<&str>,
    ) -> Result<()> {
        let body = ed::encode_ext_device_control(lock, device_type, uuid)?;
        self.account_single_rpc(
            move |_| {
                Ok((
                    ed::EXT_DEVICE_CONTROL_CGI,
                    Cow::Borrowed(ed::EXT_DEVICE_CONTROL_PATH),
                    body,
                ))
            },
            |_, raw| ed::decode_ext_device_ok(&raw),
        )
        .await
    }

    /// Toggle automatic login for a linked device (`extdeviceoplog`, CGI 4048).
    pub async fn set_ext_device_auto_login(
        &self,
        device_id: Option<&[u8]>,
        client_version: u32,
        uuid: Option<&str>,
        enabled: bool,
    ) -> Result<()> {
        let device_id = device_id.map(|b| b.to_vec());
        let uuid = uuid.map(str::to_owned);
        self.account_single_rpc(
            move |state| {
                Ok((
                    ed::EXT_DEVICE_OPLOG_CGI,
                    Cow::Borrowed(ed::EXT_DEVICE_OPLOG_PATH),
                    ed::encode_ext_device_oplog(
                        state,
                        device_id.as_deref(),
                        client_version,
                        uuid.as_deref(),
                        enabled,
                    )?,
                ))
            },
            |_, raw| ed::decode_ext_device_ok(&raw),
        )
        .await
    }

    /// Mute or unmute phone notifications while a desktop session is online (`oplog` cmdId 23/18).
    pub async fn set_online_push_mute(&self, muted: bool) -> Result<()> {
        let body = ed::encode_online_push_mute_oplog(muted)?;
        self.account_single_rpc(
            move |_| Ok((ed::OPLOG_CGI, Cow::Borrowed(ed::OPLOG_PATH), body)),
            |_, raw| ed::decode_ext_device_oplog_ok(&raw),
        )
        .await
    }

    /// Inspect a desktop login confirmation prompt (`extdeviceloginconfirmget`, CGI 971).
    pub async fn get_ext_device_login_confirm(
        &self,
        login_url: &str,
        device_name: &str,
    ) -> Result<ed::ExtDeviceLoginConfirmReply> {
        let body = ed::encode_ext_device_login_confirm_get(login_url, device_name)?;
        self.account_single_rpc(
            move |_| {
                Ok((
                    ed::EXT_DEVICE_LOGIN_CONFIRM_GET_CGI,
                    Cow::Borrowed(ed::EXT_DEVICE_LOGIN_CONFIRM_GET_PATH),
                    body,
                ))
            },
            |_, raw| ed::decode_ext_device_login_confirm_get(&raw),
        )
        .await
    }

    /// Approve a desktop login confirmation prompt (`extdeviceloginconfirmok`, CGI 972).
    pub async fn confirm_ext_device_login(
        &self,
        login_url: &str,
        sync_msg: bool,
        enable_auto_login: bool,
    ) -> Result<()> {
        let body = ed::encode_ext_device_login_confirm_ok(login_url, sync_msg, enable_auto_login)?;
        self.account_single_rpc(
            move |_| {
                Ok((
                    ed::EXT_DEVICE_LOGIN_CONFIRM_OK_CGI,
                    Cow::Borrowed(ed::EXT_DEVICE_LOGIN_CONFIRM_OK_PATH),
                    body,
                ))
            },
            |_, raw| ed::decode_ext_device_ok(&raw),
        )
        .await
    }

    /// Cancel a desktop login confirmation prompt (`extdeviceloginconfirmcancel`, CGI 973).
    pub async fn cancel_ext_device_login(&self, login_url: &str) -> Result<()> {
        let body = ed::encode_ext_device_login_confirm_cancel(login_url)?;
        self.account_single_rpc(
            move |_| {
                Ok((
                    ed::EXT_DEVICE_LOGIN_CONFIRM_CANCEL_CGI,
                    Cow::Borrowed(ed::EXT_DEVICE_LOGIN_CONFIRM_CANCEL_PATH),
                    body,
                ))
            },
            |_, raw| ed::decode_ext_device_ok(&raw),
        )
        .await
    }
}
