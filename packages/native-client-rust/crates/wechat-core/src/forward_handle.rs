//! Account-bound message-forward API: admitting a separate or combined forward
//! under its idempotency key, and reading a forward back by that key. A
//! forward's status and cancellation go through the generic operation API.
use crate::*;
use anyhow::{Context, Result};
use std::sync::Arc;
use wechat_store::Operation;

/// Message-forward operations bound to one account.
///
/// Like [`Core::groups`], binding does not look the account up. Admission
/// checks whether the daemon is stopping, the request and the idempotency key
/// before it checks the account, so an unknown account keeps getting the same
/// response: each operation checks the account where it always has.
#[derive(Clone)]
pub struct ForwardAccount {
    core: Arc<Core>,
    account: String,
}
impl Core {
    /// Bind message-forward operations to one account without starting work.
    pub fn forwards(self: &Arc<Self>, account: &str) -> ForwardAccount {
        ForwardAccount {
            core: self.clone(),
            account: account.into(),
        }
    }
}
impl ForwardAccount {
    /// Admit one forward, `separate` or `combine`, under its idempotency key,
    /// holding the account guard on a blocking thread, and start its worker
    /// when the key is new. Repeating a key with the same request returns the
    /// operation it first created. `allow_media` says whether the caller may
    /// download and forward attachments or stickers one by one.
    pub async fn forward(
        &self,
        key: &str,
        request: MessageForwardRequest,
        allow_media: bool,
    ) -> Result<Operation> {
        self.core
            .forward_messages_with_scope(&self.account, key, request.into(), allow_media)
            .await
    }
    /// Send a complete Favorites note through the same durable queue as card forwards.
    pub async fn send_note(&self, key: &str, id: u32, destination: String) -> Result<Operation> {
        let input = crate::forwards::ForwardInput::Favorite { id, destination };
        self.core
            .forward_messages_with_scope(&self.account, key, input, true)
            .await
    }

    /// The forward submitted with this idempotency key, read on a blocking
    /// thread without the account guard. Fails with `forward_not_found` when no
    /// forward used the key.
    pub async fn by_key(&self, key: &str) -> Result<Operation> {
        let core = self.core.clone();
        let account = self.account.clone();
        let key = key.to_owned();
        tokio::task::spawn_blocking(move || core.forward_by_key(&account, &key))
            .await
            .context("account worker stopped")?
    }
}
