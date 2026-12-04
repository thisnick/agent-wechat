//! Whether a backend ticket may still act on the live call.
use super::*;

impl CallService {
    /// The ticket names the live call, which is starting or connected.
    pub(super) fn ticket_current(&self, s: &State, ticket: &Ticket) -> bool {
        self.ticket_owns(s, ticket, |state| {
            matches!(
                state,
                CallState::Dialing
                    | CallState::Ringing
                    | CallState::Connecting
                    | CallState::Connected
            )
        })
    }

    /// The call is `Ending` with its owner still in place, as when its actor
    /// called `ending()`. A cancel of a pending start doesn't match, because it
    /// sets `cancellation_requested`, nor does a shutdown, which drops the
    /// owner. An end action the owner sends after the start was admitted does
    /// match; `ownership.result` then rejects the older start ticket.
    pub(super) fn ticket_ending(&self, s: &State, ticket: &Ticket) -> bool {
        self.ticket_owns(s, ticket, |state| state == CallState::Ending)
    }

    fn ticket_owns(
        &self,
        s: &State,
        ticket: &Ticket,
        in_state: impl Fn(CallState) -> bool,
    ) -> bool {
        let Some(call) = s.call.as_ref().filter(|call| {
            call.identity == ticket.identity()
                && &call.authority == ticket.authority()
                && !call.revoked
                && !call.cancellation_requested
                && in_state(call.state)
        }) else {
            return false;
        };
        let Some(owner) = call.owner.as_ref().and_then(|owner| s.clients.get(owner)) else {
            return false;
        };
        owner.control
            && !owner.events.is_closed()
            && owner.authority == call.authority
            && self.backend.authority(&call.authority.account_id).as_ref() == Some(&call.authority)
    }
}
