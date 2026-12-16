//! Read and update the signed-in account’s profile picture. No contact cache writes.
use super::*;
use wechat_protocol::NativeClient;

fn secure_url(source: &str) -> Result<String> {
    let mut url = wechat_protocol::media::validate_avatar_url(source)?;
    if url.scheme() == "http" {
        url.set_scheme("https")
            .map_err(|_| anyhow::anyhow!(codes::AVATAR_NOT_ADVERTISED))?;
    }
    Ok(url.into())
}

async fn original(core: &Core, client: &NativeClient) -> Result<Vec<u8>> {
    let lease = client.account_lease()?;
    let own = client.account_identity()?.own_username;
    let lookup = client
        .lookup_contacts_receipt(std::slice::from_ref(&own))
        .await?
        .value;
    let [contact] = lookup.contacts.as_slice() else {
        bail!(codes::AVATAR_NOT_ADVERTISED);
    };
    ensure!(
        contact.username == own && lookup.results.iter().all(|v| *v == 0),
        codes::AVATAR_NOT_ADVERTISED
    );
    let source = contact
        .large_avatar_url
        .as_deref()
        .context(codes::AVATAR_NOT_ADVERTISED)?;
    let source = secure_url(source)?;
    let http = crate::upstream::public_media_http(&*core.upstream)?;
    let image = wechat_protocol::media::download_advertised_avatar_async(&source, &*http).await?;
    ensure!(lease.current(), codes::SESSION_SUPERSEDED);
    Ok(image)
}

impl Core {
    /// Maximum decoded image length accepted for a profile update.
    pub const MAX_OWN_AVATAR_BYTES: usize = NativeClient::MAX_OWN_AVATAR_BYTES;

    /// Validate a candidate before making any contact request.
    pub fn valid_own_avatar(bytes: &[u8]) -> bool {
        NativeClient::valid_own_avatar(bytes)
    }

    /// Retrieve the large profile picture advertised for this connected account.
    pub async fn own_avatar(&self, account: &str) -> Result<Vec<u8>> {
        let (_, epoch) = self.authorized_contact_admission(account)?;
        let client = self.native_account(account, NativeOptions::default())?;
        let current = original(self, &client).await?;
        ensure!(
            self.authorized_contact_admission(account)?.1 == epoch,
            codes::SESSION_SUPERSEDED
        );
        Ok(current)
    }

    /// Upload a new picture without fetching the previous avatar.
    pub async fn set_own_avatar(self: &Arc<Self>, account: &str, image: Vec<u8>) -> Result<()> {
        let (_, epoch) = self.authorized_contact_admission(account)?;
        let client = self.native_account(account, NativeOptions::default())?;
        let lease = client.account_lease()?;
        let core = self.clone();
        let account = account.to_owned();
        client
            .upload_own_avatar_guarded(image, move || {
                ensure!(
                    lease.current() && core.authorized_contact_admission(&account)?.1 == epoch,
                    codes::SESSION_SUPERSEDED
                );
                Ok(())
            })
            .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn own_avatar_only_fetches_secure_advertised_sources() {
        assert_eq!(
            secure_url("http://wx.qlogo.cn/example/0").unwrap(),
            "https://wx.qlogo.cn/example/0"
        );
        assert!(secure_url("https://example.org/not-allowed").is_err());
    }
}
