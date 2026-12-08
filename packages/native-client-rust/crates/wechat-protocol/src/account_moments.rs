//! Account-owned Moments reads (CGI 211, 212 and 210). Each is a read; a lost
//! reply can be requested again.
use super::*;
use crate::moments;

impl NativeClient {
    /// Read one page of the account's Moments feed.
    pub async fn moments_timeline(
        &self,
        request: &moments::TimelineRequest,
    ) -> Result<moments::TimelinePage> {
        let request = request.clone();
        self.account_single_rpc(
            move |state| {
                Ok((
                    moments::TIMELINE_CGI,
                    Cow::Borrowed(moments::TIMELINE_PATH),
                    moments::timeline_request(state, &request)?,
                ))
            },
            |_, raw| moments::decode_timeline(&raw),
        )
        .await
    }

    /// Read one page of one person's Moments album, the account's own included.
    pub async fn moments_user_page(
        &self,
        request: &moments::UserPageRequest,
    ) -> Result<moments::UserPage> {
        let request = request.clone();
        self.account_single_rpc(
            move |state| {
                Ok((
                    moments::USER_PAGE_CGI,
                    Cow::Borrowed(moments::USER_PAGE_PATH),
                    moments::user_page_request(state, &request)?,
                ))
            },
            |_, raw| moments::decode_user_page(&raw),
        )
        .await
    }

    /// Read one Moments post. `None` when the server returns no post for the ID.
    pub async fn moments_object_detail(&self, id: u64) -> Result<Option<moments::SnsObject>> {
        self.account_single_rpc(
            move |state| {
                Ok((
                    moments::OBJECT_DETAIL_CGI,
                    Cow::Borrowed(moments::OBJECT_DETAIL_PATH),
                    moments::object_detail_request(state, id)?,
                ))
            },
            move |_, raw| moments::decode_object_detail(&raw, id),
        )
        .await
    }

    /// Fetch the normal-domain Moments CDN upload configuration (`getcdndns`, CGI 379).
    pub async fn moments_sns_cdn_config(
        &self,
        route: moments::SnsNormalCdnRoute,
    ) -> Result<crate::media::CdnConfig> {
        self.account_single_rpc(
            move |state| {
                Ok((
                    moments::CDN_CONFIG_CGI,
                    Cow::Borrowed(moments::CDN_CONFIG_PATH),
                    moments::cdn_config_request(state)?,
                ))
            },
            move |state, raw| moments::decode_sns_normal_cdn_config(&raw, state, route),
        )
        .await
    }

    /// Upload one prepared Moments image or video to a normal-domain SNS CDN route.
    pub async fn moments_upload_media(
        &self,
        route: moments::SnsNormalCdnRoute,
        request: &moments::SnsUploadRequest,
    ) -> Result<moments::SnsUploadReceipt> {
        let config = self.moments_sns_cdn_config(route).await?;
        moments::upload_sns_media_async(
            &config,
            request,
            self.transport.streams.as_ref(),
            self.transport.clock.as_ref(),
            |_, _| {
                if let Some(scope) = &self.scope {
                    let _ = scope.account()?;
                }
                Ok(())
            },
        )
        .await
    }
}
