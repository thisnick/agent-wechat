//! The ring-limit decision for an acknowledged incoming offer.
use super::super::super::notifications::IncomingRing;
use super::*;

impl CallService {
    /// Decide where an acknowledged offer stands for its actor, under one lock
    /// and from one clock reading. An owner's accepted Answer or Reject takes
    /// precedence over the ring limit: the service checked the limit when it
    /// accepted that action, and the actor must wait for its delivery. That
    /// lasts only while the action can still arrive: once its delivery failed
    /// (the call is then uncertain) the offer is revoked.
    pub(crate) fn incoming_ring(
        &self,
        authority: &AccountAuthority,
        identity: &CallIdentity,
    ) -> IncomingRing {
        let Ok(s) = self.lock() else {
            return IncomingRing::Revoked;
        };
        let now = Instant::now();
        let Some(entry) = s.incoming.entries.get(identity.call_id()).filter(|entry| {
            entry.identity.as_ref() == Some(identity) && entry.note.lease.authority() == authority
        }) else {
            return IncomingRing::Revoked;
        };
        let Some(call) = s.call.as_ref().filter(|call| {
            &call.identity == identity
                && &call.authority == authority
                && call.direction == CallDirection::Incoming
                && !call.revoked
        }) else {
            return IncomingRing::Revoked;
        };
        if let Some(owner) = &call.owner {
            let connected = s.clients.get(owner).is_some_and(|peer| {
                peer.control && !peer.events.is_closed() && &peer.authority == authority
            });
            // Answer leaves the call connecting, Reject ending; an undelivered
            // action makes it uncertain.
            let pending = matches!(
                call.state,
                CallState::Connecting | CallState::Connected | CallState::Ending
            );
            return if connected && pending {
                IncomingRing::Claimed
            } else {
                IncomingRing::Revoked
            };
        }
        if now >= entry.expires {
            return IncomingRing::Expired;
        }
        if entry.cancelled
            || call.cancellation_requested
            || !matches!(call.state, CallState::Ringing | CallState::Offered)
        {
            return IncomingRing::Revoked;
        }
        if Self::ready_for(&s, identity.call_id(), &entry.note) {
            IncomingRing::Ringing
        } else {
            IncomingRing::Unready
        }
    }
}
