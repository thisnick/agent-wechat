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

    /// Publish one Moments post (CGI 209 `mmsnspost`).
    pub async fn moments_post(
        &self,
        request: &moments::SnsPostRequest,
    ) -> Result<moments::SnsObject> {
        let request = request.clone();
        self.account_single_rpc(
            move |state| {
                Ok((
                    moments::POST_CGI,
                    Cow::Borrowed(moments::POST_PATH),
                    moments::post_request(state, &request)?,
                ))
            },
            |_, raw| moments::decode_post_response(&raw),
        )
        .await
    }
}
