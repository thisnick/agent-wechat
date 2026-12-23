//! Recall several own messages of one chat in one request.
//!
//! The Linux client's recall manager owns this route (CGI 24609) next to the
//! single recall (CGI 594). The request names the chat once and each message by
//! its full 64-bit server identity; the reply carries one status per message.
//! Callers must persist admission before calling; errors never authorize retry.
use super::revoke::MessageRecallReply;
use super::*;
use anyhow::Context;

pub(crate) const CGI: u16 = 24609;
pub(crate) const PATH: &str = "/cgi-bin/micromsg-bin/batchrevokemsg";
/// Most messages one batch recall accepts. This is this client's own bound; the
/// service's limit is not known.
pub const BATCH_RECALL_MAX: usize = 100;

/// Own messages of one chat to recall in one request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BatchMessageRecall {
    /// The chat all the messages are in.
    pub peer_username: String,
    /// Server ID of each message as an exact decimal string, without repeats.
    pub server_ids: Vec<String>,
    /// Current time in Unix seconds.
    pub requested_at: u32,
}

impl BatchMessageRecall {
    /// Check the chat, the time and every server ID before any request.
    pub fn validate(&self) -> Result<()> {
        ensure!(
            !self.peer_username.is_empty()
                && self.peer_username.len() <= 512
                && !self.peer_username.chars().any(char::is_control),
            "Invalid recall identity"
        );
        ensure!(self.requested_at != 0, "Invalid recall time");
        self.ids().map(|_| ())
    }

    fn ids(&self) -> Result<Vec<u64>> {
        ensure!(
            (1..=BATCH_RECALL_MAX).contains(&self.server_ids.len()),
            "Invalid recall message count"
        );
        let mut ids = Vec::with_capacity(self.server_ids.len());
        for text in &self.server_ids {
            let id = text
                .parse::<u64>()
                .ok()
                .filter(|id| *id != 0 && id.to_string() == *text && !ids.contains(id))
                .context("Invalid recall server identity")?;
            ids.push(id);
        }
        Ok(ids)
    }
}

pub(crate) fn request(state: &AccountState, recall: &BatchMessageRecall) -> Result<Vec<u8>> {
    state.validate()?;
    recall.validate()?;
    let ids = recall.ids()?;
    ensure!(
        !state.own_username.is_empty()
            && state.own_username.len() <= 256
            && !state.own_username.chars().any(char::is_control),
        "Invalid recall sender"
    );
    let mut fields = vec![
        p::bytes(1, &wire::base_request(&state.device, state.uin, 0)?),
        p::bytes(2, state.own_username.as_bytes()),
        p::bytes(3, recall.peer_username.as_bytes()),
        p::uint(4, ids.len() as u64),
        p::uint(5, u64::from(recall.requested_at)),
    ];
    fields.extend(ids.iter().map(|id| p::bytes(6, &p::uint(1, *id))));
    p::message(&fields)
}

fn status(base: &[u8]) -> Result<MessageRecallReply> {
    let raw = p::scalar(&p::decode(base)?, 1)?;
    let service_code = raw as u32 as i32;
    ensure!(
        raw <= u64::from(u32::MAX) || raw == i64::from(service_code) as u64,
        "Invalid recall response status"
    );
    Ok(MessageRecallReply {
        service_code,
        accepted: service_code == 0,
    })
}

/// The status of each requested message, in request order. `None` means the
/// reply does not say what happened to that message, so its outcome is unknown.
pub(crate) fn response(
    recall: &BatchMessageRecall,
    bytes: &[u8],
) -> Result<Vec<Option<MessageRecallReply>>> {
    let fields = p::decode(bytes)?;
    let whole = status(p::data(&fields, 1)?)?;
    let mut items = Vec::new();
    for field in fields.iter().filter(|field| field.number == 3) {
        let p::Value::Bytes(item) = &field.value else {
            anyhow::bail!("Invalid batch recall item");
        };
        let item = p::decode(item)?;
        // An item without a status leaves that message's outcome unknown.
        let reply = match p::optional_data(&item, 1)? {
            Some(base) => Some(status(base)?),
            None => None,
        };
        items.push((p::scalar(&item, 2)?, reply));
    }
    Ok(recall
        .ids()?
        .iter()
        .map(|id| {
            let mut found = items.iter().filter(|(item, _)| item == id);
            match (found.next(), found.next()) {
                // A refused request without this item refused the message too.
                (None, _) => (!whole.accepted).then(|| whole.clone()),
                (Some((_, reply)), None) => reply
                    .clone()
                    .filter(|reply| whole.accepted || !reply.accepted),
                // Two answers for one message are no answer.
                (Some(_), Some(_)) => None,
            }
        })
        .collect())
}

#[cfg(test)]
#[path = "batch_revoke_tests.rs"]
mod tests;
