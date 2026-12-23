//! Account-owned Mini Program lookups.
use super::*;
use crate::miniprogram;

impl NativeClient {
    /// Read a Mini Program's public information by AppID (`wxaattrsync`). It doesn't open the
    /// program.
    pub async fn mini_program_info(&self, app_id: &str) -> Result<miniprogram::MiniProgramInfo> {
        let (request, reply) = (app_id.to_owned(), app_id.to_owned());
        self.account_single_rpc(
            move |state| {
                Ok((
                    miniprogram::INFO_CGI,
                    Cow::Borrowed(miniprogram::INFO_PATH),
                    miniprogram::encode_info_request(state, &request)?,
                ))
            },
            move |_, raw| miniprogram::decode_info_reply(&raw, &reply),
        )
        .await
    }

    /// Ask where to download the whole package of a Mini Program's released `version`
    /// (`getwxacdndownloadurl`). `md5` is that version's checksum from
    /// [`mini_program_info`](Self::mini_program_info).
    pub async fn mini_program_package_link(
        &self,
        app_id: &str,
        version: u32,
        md5: &str,
    ) -> Result<miniprogram::MiniProgramPackageLink> {
        let (app_id, md5) = (app_id.to_owned(), md5.to_owned());
        self.account_single_rpc(
            move |state| {
                Ok((
                    miniprogram::PACKAGE_LINK_CGI,
                    Cow::Borrowed(miniprogram::PACKAGE_LINK_PATH),
                    miniprogram::encode_package_link_request(state, &app_id, version, &md5)?,
                ))
            },
            move |_, raw| miniprogram::decode_package_link_reply(&raw),
        )
        .await
    }
}
