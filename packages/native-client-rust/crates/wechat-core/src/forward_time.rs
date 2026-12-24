//! When a forwarded message is sent.
//!
//! A forward is planned once, and each step waits for the ones before it, so
//! the planned times can be minutes away from the real ones. The message gets
//! the time its step is submitted, which its receipt keeps for the profile.
use super::ForwardStepPayload;

impl ForwardStepPayload {
    /// This step with the time it is sent, instead of the planned one. Media
    /// and stickers get their time from their own job. Without a time, as in a
    /// receipt of an older version, the planned one stays.
    pub(super) fn sent_at(&self, time: Option<u32>) -> Self {
        let mut step = self.clone();
        match (&mut step, time) {
            (
                Self::Text { created_at, .. }
                | Self::ContactCard { created_at, .. }
                | Self::Location { created_at, .. }
                | Self::AppMsg { created_at, .. },
                Some(time),
            ) => *created_at = time,
            _ => {}
        }
        step
    }
}

#[cfg(test)]
#[path = "forward_time_tests.rs"]
mod tests;
