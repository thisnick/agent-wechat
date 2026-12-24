//! Sending a location pin through `POST /sends` (`kind: "location"`). A child
//! of runtime so the send intent uses the actual `SendPayload` type.
use super::*;

impl Core {
    /// Send a location pin to a chat. Like other sends it is submitted once, and
    /// an accepted pin is saved to the account's own history.
    pub async fn send_location(
        self: &Arc<Self>,
        account: &str,
        key: &str,
        request: crate::LocationSendRequest,
    ) -> Result<SendIntent> {
        let options = SendOptions {
            location: Some(request.resolve()?),
            ..Default::default()
        };
        self.queue_message_send(account, key, request.destination(), "", options)
            .await
    }
}

#[cfg(test)]
#[path = "location_send_tests.rs"]
mod tests;
