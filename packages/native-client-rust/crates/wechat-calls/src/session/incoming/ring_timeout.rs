//! The callee's ring timeout (the official AcceptTimeout) for an ACKed offer.

use super::*;

impl NativeIncomingSession {
    /// End an ACKed, unanswered offer at its ring limit as the official client
    /// does (AcceptTimeout): one Exit3380 with wire reason 4 and `talk_fail`
    /// set. Never Reject and no ACK update. The owner ends the call locally
    /// whatever the outcome; a failed or uncertain Exit is not retried.
    pub fn accept_timeout(
        &mut self,
        client: &impl PersonalTransport,
        state: &mut AccountState,
        current: AppAuthority,
        tasks: TaskIds,
    ) -> Result<()> {
        self.base.check(state, current)?;
        ensure!(
            self.phase == IncomingPhase::Acknowledged && !self.timeout_spent,
            "Incoming ring timeout unavailable"
        );
        self.base.reserve(tasks)?;
        self.timeout_spent = true;
        self.phase = IncomingPhase::Ending;
        let room = self.invite.room;
        let result: Result<()> = (|| {
            let inputs = self.base.parameters.inputs();
            let request = personal::exit_accept_timeout(&inputs, room, tasks.sdk)?;
            let inner = request.body.as_deref().expect("prepared ring-timeout Exit");
            let operation = CallOperation::Exit;
            let raw = self.transfer(client, state, current, operation, inner, tasks.host)?;
            let exit = fields(&raw)?;
            ensure!(
                number(&exit, 1, None)? == room.room
                    && number(&exit, 2, None)? == room.room_key
                    && number(&exit, 3, None)? == u64::from(room.own_member),
                "Incoming ring-timeout Exit identity mismatch"
            );
            Ok(())
        })();
        let unsent = result
            .as_ref()
            .is_err_and(|error| error.is::<CallRpcNotSubmitted>());
        // A known unsent Exit keeps the ACKed phase for a later Cancel, as Reject does.
        let (phase, base) = match (&result, unsent) {
            (Ok(()), _) => (IncomingPhase::Finished, PersonalPhase::Finished),
            (Err(_), true) => (IncomingPhase::Acknowledged, PersonalPhase::Ringing),
            (Err(_), false) => (IncomingPhase::Uncertain, PersonalPhase::Uncertain),
        };
        self.phase = phase;
        self.base.phase = base;
        result
    }
}
