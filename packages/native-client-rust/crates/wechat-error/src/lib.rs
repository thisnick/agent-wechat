//! The error codes that the daemon's crates raise and its API reports.
//!
//! A code is a short stable name such as `idempotency_conflict`. The HTTP API
//! turns it into a status and the `code` field that `wx`, the SDK and the UI
//! act on. Every code is declared once in [`codes`], so a mistyped name does
//! not compile, and code that needs to know which error it has compares
//! [`ErrorCode`] values, not message text.
//!
//! Raise a code with `anyhow`'s macros and methods:
//!
//! ```
//! use anyhow::{bail, ensure, Context as _};
//! use wechat_error::{codes, ErrorCode};
//!
//! fn find(id: &str) -> anyhow::Result<u32> {
//!     ensure!(!id.is_empty(), codes::INVALID_REQUEST);
//!     // Replaces the parse error's message and keeps it as the cause.
//!     let number: u32 = id.parse().context(codes::INVALID_CURSOR)?;
//!     if number == 0 {
//!         bail!(codes::CALL_NOT_FOUND);
//!     }
//!     Ok(number)
//! }
//!
//! assert_eq!(ErrorCode::of(&find("").unwrap_err()), Some(codes::INVALID_REQUEST));
//! assert_eq!(ErrorCode::of(&find("x").unwrap_err()), Some(codes::INVALID_CURSOR));
//! assert!(codes::CALL_NOT_FOUND.is(&find("0").unwrap_err()));
//! ```
//!
//! The published crates do not depend on this crate. Their errors are plain
//! messages or their own types.

use std::fmt;

pub mod codes;

/// One error code. Its text is what [`fmt::Display`] prints, so an error
/// raised from a code has the code as its message.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ErrorCode(&'static str);

impl ErrorCode {
    /// The code's text, as the API reports it.
    pub const fn as_str(self) -> &'static str {
        self.0
    }

    /// The code `error` reports: the declared code that its message is, or
    /// `None`. The message is the outermost layer, so a plain message added
    /// as context on top of a code hides it; see [`ErrorCode::is_in`].
    ///
    /// The lookup is by text so that it also recognizes a code raised as a
    /// plain message. The published crates and the simulator raise codes that
    /// way, because they do not depend on this crate.
    pub fn of(error: &anyhow::Error) -> Option<Self> {
        let message = error.to_string();
        codes::ALL
            .binary_search_by(|(_, code)| code.0.cmp(message.as_str()))
            .ok()
            .map(|index| codes::ALL[index].1)
    }

    /// Whether `error` reports this code. See [`ErrorCode::of`].
    pub fn is(self, error: &anyhow::Error) -> bool {
        Self::of(error) == Some(self)
    }

    /// Whether this code is `error` or any of its causes. Use it where a
    /// message may have been added on top of the code.
    ///
    /// Like [`ErrorCode::of`], it compares message text, here each cause's:
    /// `anyhow` does not expose a code given as context below another layer.
    /// Callers compare codes and leave the text to these two functions.
    pub fn is_in(self, error: &anyhow::Error) -> bool {
        error.chain().any(|cause| cause.to_string() == self.0)
    }
}

impl fmt::Display for ErrorCode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.0)
    }
}

impl std::error::Error for ErrorCode {}

#[cfg(test)]
mod tests {
    use super::{codes, ErrorCode};
    use anyhow::{anyhow, Context as _};

    #[test]
    fn an_error_raised_from_a_code_prints_and_reports_it() {
        let error = anyhow!(codes::INVALID_REQUEST);
        assert_eq!(error.to_string(), "invalid_request");
        assert_eq!(ErrorCode::of(&error), Some(codes::INVALID_REQUEST));
        assert!(codes::INVALID_REQUEST.is(&error));
        assert!(!codes::INVALID_CURSOR.is(&error));
    }

    #[test]
    fn a_code_given_as_context_is_reported_and_keeps_the_cause() {
        let cause = std::io::Error::other("disk");
        let error = Err::<(), _>(cause)
            .context(codes::INVALID_CURSOR)
            .unwrap_err();
        assert_eq!(ErrorCode::of(&error), Some(codes::INVALID_CURSOR));
        assert!(error.downcast_ref::<std::io::Error>().is_some());
    }

    #[test]
    fn a_message_on_top_of_a_code_hides_it_from_of_but_not_from_is_in() {
        let error = anyhow!(codes::INVALID_REQUEST).context("while saving");
        assert_eq!(ErrorCode::of(&error), None);
        assert!(codes::INVALID_REQUEST.is_in(&error));
        assert!(!codes::INVALID_CURSOR.is_in(&error));
    }

    #[test]
    fn the_outer_code_is_reported_and_both_are_in_the_chain() {
        let error = anyhow!(codes::INVALID_REQUEST).context(codes::INVALID_CURSOR);
        assert_eq!(ErrorCode::of(&error), Some(codes::INVALID_CURSOR));
        assert!(codes::INVALID_REQUEST.is_in(&error));
        assert!(codes::INVALID_CURSOR.is_in(&error));
    }

    #[test]
    fn a_declared_code_raised_as_a_plain_message_is_still_recognized() {
        let error = anyhow!("invalid_request");
        assert_eq!(ErrorCode::of(&error), Some(codes::INVALID_REQUEST));
        assert!(codes::INVALID_REQUEST.is_in(&error));
    }

    #[test]
    fn a_message_that_is_not_a_declared_code_reports_none() {
        assert_eq!(ErrorCode::of(&anyhow!("disk full")), None);
        assert_eq!(ErrorCode::of(&anyhow!("invalid_request ")), None);
        assert_eq!(ErrorCode::of(&anyhow!("not_a_declared_code")), None);
    }

    #[test]
    fn every_code_is_named_after_its_text_and_listed_once_in_order() {
        for pair in codes::ALL.windows(2) {
            assert!(pair[0].1 < pair[1].1, "{:?} is out of order", pair[1].0);
        }
        for (name, code) in codes::ALL {
            assert_eq!(name.to_lowercase(), code.as_str());
            assert!(code
                .as_str()
                .bytes()
                .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'_'));
        }
    }
}
