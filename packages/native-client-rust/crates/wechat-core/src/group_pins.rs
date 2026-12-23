//! Messages pinned in a joined group. WeChat keeps the list, so each call reads
//! it live. Like the official client, it then saves the list in the profile's
//! record of the group, and nowhere else.
//!
//! A change reads the list first and sends nothing when the group already is as
//! asked, sends its request once, and then reads the list again: the list, not
//! the reply, shows whether the change happened. Repeating a change is
//! therefore safe, also after a lost reply.
use super::live::LiveGroup;
use super::*;
use crate::peer_classification::PeerBusinessKind;
use crate::{GroupPin, GroupPinLimit, GroupPinList, GroupPinRequest};
use wechat_protocol::{GroupPinChange, ServiceRejected};

/// How many messages a group can have pinned. WeChat makes room for one more
/// by removing the earliest pin.
const MAX_PINS: usize = 5;

impl Core {
    /// The messages pinned in a group this account has joined.
    pub(crate) async fn group_pins(
        self: &Arc<Self>,
        account: &str,
        group: &str,
    ) -> Result<GroupPinList> {
        self.live_group(account, group, "group_pins", |live| {
            let pins = live.pins()?;
            Ok(GroupPinList {
                items: pins.iter().map(|pin| live.payload(pin)).collect(),
            })
        })
        .await
    }

    /// Pin a stored message, or return its pin when it already has one. In a
    /// full group this replaces the earliest pin, which the caller must allow.
    pub(crate) async fn pin_group_message(
        self: &Arc<Self>,
        account: &str,
        group: &str,
        request: &GroupPinRequest,
    ) -> Result<GroupPin> {
        let changing = self.lock_operation(account, "group_pins").await?;
        let message_id = request.message_id.clone();
        let replace_earliest = request.replace_earliest.unwrap_or_default();
        self.live_group(account, group, "group_pins", move |live| {
            let _changing = changing;
            let change = live.pin_of_message(&message_id)?;
            let listed = |pins: Vec<wechat_protocol::GroupPin>| {
                pins.into_iter()
                    .find(|pin| pin.server_id == change.server_id())
            };
            let pins = live.pins()?;
            let earliest = (pins.len() >= MAX_PINS)
                .then(|| pins.iter().min_by_key(|pin| pin.id).cloned())
                .flatten();
            if let Some(pin) = listed(pins) {
                return Ok(live.payload(&pin));
            }
            if let Some(earliest) = earliest.filter(|_| !replace_earliest) {
                return Err(GroupPinLimit {
                    earliest: live.payload(&earliest),
                }
                .into());
            }
            let pin = live.change(&change, listed)?;
            Ok(live.payload(&pin))
        })
        .await
    }

    /// Remove the pin with this ID, whoever pinned the message.
    pub(crate) async fn unpin_group_message(
        self: &Arc<Self>,
        account: &str,
        group: &str,
        pin_id: u32,
    ) -> Result<GroupPin> {
        let changing = self.lock_operation(account, "group_pins").await?;
        self.live_group(account, group, "group_pins", move |live| {
            let _changing = changing;
            let pin = live
                .pins()?
                .into_iter()
                .find(|pin| pin.id == pin_id)
                .context(codes::GROUP_PIN_NOT_FOUND)?;
            let unpin = GroupPinChange::Unpin {
                server_id: pin.server_id,
            };
            live.change(&unpin, |pins| {
                pins.iter()
                    .all(|listed| listed.server_id != pin.server_id)
                    .then_some(())
            })?;
            Ok(live.payload(&pin))
        })
        .await
    }
}

impl LiveGroup {
    fn pins(&mut self) -> Result<Vec<wechat_protocol::GroupPin>> {
        let raw = self.request(|upstream, state, group| upstream.group_detail_raw(state, group))?;
        let pins = wechat_protocol::decode_group_pins(&raw).map_err(|error| {
            if authentication_required(&error) {
                error
            } else {
                error.context(codes::GROUP_PINS_UNAVAILABLE)
            }
        })?;
        self.save_details(&raw);
        Ok(pins)
    }

    /// Save the details the pins came with in the profile. The pins are known
    /// either way, so a failure is only logged and the next read saves them.
    ///
    /// This leaves the group's revision alone: a changed one would make a group
    /// change or refresh that is under way drop its own result.
    fn save_details(&self, raw: &[u8]) {
        let intent = format!("group-pins:{}", uuid::Uuid::new_v4());
        let saved = self
            .core
            .project_group_detail(&self.account, &self.group, raw, 0, &intent);
        if let Err(error) = saved {
            eprintln!("[wechat-groups] a group's pinned messages were not saved: {error:#}");
        }
    }

    /// Send one change, then read the list once for `applied` to find its
    /// result in. A refusal and a request reported as not submitted keep their
    /// own error; any other outcome the list does not confirm is uncertain,
    /// even where the request may never have been sent.
    fn change<T>(
        &mut self,
        change: &GroupPinChange,
        applied: impl FnOnce(Vec<wechat_protocol::GroupPin>) -> Option<T>,
    ) -> Result<T> {
        let sent = self
            .request(|upstream, state, group| upstream.group_pin_change_raw(state, group, change))
            .and_then(|raw| wechat_protocol::decode_group_pin_change(&raw));
        let lost = match sent {
            Ok(()) => None,
            Err(error)
                if error.is::<wechat_protocol::NativeRequestNotSubmitted>()
                    || authentication_required(&error) =>
            {
                return Err(error)
            }
            Err(error) if ServiceRejected::find(&error).is_some() => {
                return Err(error.context(codes::GROUP_PIN_REJECTED))
            }
            Err(error) => Some(error),
        };
        let pins = self
            .pins()
            .map_err(|error| error.context(codes::GROUP_PIN_UNCERTAIN))?;
        applied(pins).ok_or_else(|| match lost {
            Some(error) => error.context(codes::GROUP_PIN_UNCERTAIN),
            None => codes::GROUP_PIN_UNCERTAIN.into(),
        })
    }

    /// The request that pins a stored message of this group.
    fn pin_of_message(&self, message_id: &str) -> Result<GroupPinChange> {
        let id = crate::source_message_id(message_id).context(codes::MESSAGE_NOT_FOUND)?;
        // The message table is named after its chat.
        ensure!(
            id.table == crate::quote_send::message_table(&self.group),
            codes::MESSAGE_NOT_FOUND
        );
        let own = self
            .core
            .profile_username(&self.account)?
            .context(codes::AUTH_REQUIRED)?;
        let reader = self.core.profile_reader_owned(&self.account)?;
        let message = match reader.message(&id, Some(&own)) {
            Ok(message) => message,
            Err(
                wechat_profile::ProfileError::NotCached
                | wechat_profile::ProfileError::InvalidQuery,
            ) => bail!(codes::MESSAGE_NOT_FOUND),
            Err(error) => return Err(error.into()),
        };
        // A message without a server ID was never accepted by WeChat.
        let server_id = message
            .server_message_id
            .as_deref()
            .and_then(|id| id.parse::<u64>().ok())
            .filter(|id| *id != 0)
            .context(codes::GROUP_PIN_UNSUPPORTED_MESSAGE)?;
        ensure!(
            !self.core.quote_is_recalled(
                &self.account,
                &self.group,
                &server_id.to_string(),
                &reader,
                Some(&own)
            )?,
            codes::MESSAGE_RECALLED
        );
        let sender = match message.outgoing {
            Some(true) => Some(own.as_str()),
            _ => message.sender.as_deref().filter(|id| !id.is_empty()),
        }
        .context(codes::GROUP_PIN_UNSUPPORTED_MESSAGE)?;
        let summary = crate::group_pin_summary::pin_summary(&message, Some(&own), |id| {
            let metadata = reader.peer_metadata(&[id.to_owned()]).unwrap_or_default();
            crate::peer_classification::peer_classification(id, metadata.get(id)).business_kind
                == Some(PeerBusinessKind::ServiceAccount)
        })
        .context(codes::GROUP_PIN_UNSUPPORTED_MESSAGE)?;
        Ok(GroupPinChange::Pin {
            server_id,
            message_type: u32::try_from(message.message_type)?,
            summary,
            sender: sender.to_owned(),
        })
    }

    /// This account's copy of a pinned message. The pin stands on its own, so
    /// history that can't be read counts as having no copy, as do two copies,
    /// which don't say which one is meant.
    fn stored_message(&self, server_id: u64) -> Option<wechat_profile::Message> {
        let mut found = self
            .core
            .profile_reader_owned(&self.account)
            .ok()?
            .messages_by_server_id(&self.group, &server_id.to_string(), None)
            .ok()?;
        found.pop().filter(|_| found.is_empty())
    }

    fn payload(&self, pin: &wechat_protocol::GroupPin) -> GroupPin {
        GroupPin {
            id: pin.id,
            message_id: self
                .stored_message(pin.server_id)
                .and_then(|message| crate::message_id(&message.id).ok()),
            server_id: pin.server_id.to_string(),
            message_type: pin.message_type,
            summary: pin.summary.clone(),
            sender_id: Some(pin.sender.clone()).filter(|id| !id.is_empty()),
            pinned_by_id: pin.pinned_by.clone(),
        }
    }
}

#[cfg(test)]
#[path = "group_pins_tests.rs"]
mod tests;
