//! Account-owned voice upload requests (CGI 127 `uploadvoice`).
use super::*;

impl NativeClient {
    /// Upload and submit one encoded voice note.
    pub async fn send_voice(
        &self,
        destination: &str,
        client_id: &str,
        created_at: u32,
        duration_ms: u32,
        encoded: &[u8],
    ) -> Result<crate::media_send::MediaSendResult> {
        self.send_voice_with_quote(
            destination,
            client_id,
            created_at,
            duration_ms,
            encoded,
            None,
        )
        .await
    }

    /// Upload and submit one encoded voice note, optionally carrying a compact reply reference
    /// (`<extcommoninfo><refermsg>`) in CGI 127 field 24 on every upload piece.
    pub async fn send_voice_with_quote(
        &self,
        destination: &str,
        client_id: &str,
        created_at: u32,
        duration_ms: u32,
        encoded: &[u8],
        quote: Option<crate::media_send::MediaQuote>,
    ) -> Result<crate::media_send::MediaSendResult> {
        let transport = self.transport.clone();
        let options = self.options.clone();
        let (destination, client_id) = (destination.to_owned(), client_id.to_owned());
        let encoded = encoded.to_vec();
        let runner = transport.clone();
        self.run_account_exchange(&runner, move |mut parts| async move {
            let result = async {
                let mut upload = crate::media_send::VoiceUpload::new(
                    &destination,
                    &client_id,
                    created_at,
                    duration_ms,
                    &encoded,
                )?;
                if let Some(quote) = quote {
                    upload = upload.with_quote(quote);
                }
                loop {
                    let request = Zeroizing::new(upload.request(&parts.state)?);
                    let reply = Self::async_authenticated_rpc_step(
                        &options,
                        &transport,
                        &parts.owner.short_link,
                        &parts.exchange,
                        &parts.cancellation,
                        &mut parts.state,
                        &mut parts.prior_admission,
                        127,
                        "/cgi-bin/micromsg-bin/uploadvoice",
                        &request,
                        || Ok(()),
                    )
                    .await?;
                    if let Some(done) = upload.accept_reply(&reply)? {
                        return Ok(done);
                    }
                }
            }
            .await;
            (parts, result)
        })
        .await
    }
}
