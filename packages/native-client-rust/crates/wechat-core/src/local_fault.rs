//! Tells a failure of this computer's files apart from a failed connection.
//!
//! Both can arrive as a `std::io::Error`: a refused connection is one, and so
//! is an open that found no free file descriptor. So this looks at which
//! error it is, never only at its type, and never at its text.
//!
//! What it can't tell: the native transport keeps only the text of a failed
//! socket, so running out of files there still looks like a lost connection.
//! SQLite and `ProfileError` don't say why a database couldn't be used, so
//! running out of files there is a storage failure.

use crate::authentication_required;
use serde::{Deserialize, Serialize};
use ts_rs::TS;
use wechat_error::{codes, ErrorCode};
use wechat_profile::ProfileError;

/// A problem on the computer the daemon runs on that stopped it before it
/// could use WeChat.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, TS, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum LocalFault {
    /// The daemon, or the whole computer, has as many files open as the
    /// system allows.
    TooManyOpenFiles,
    /// The daemon could not read or write its data or the account's profile,
    /// for example because the disk is full or read-only.
    LocalStorageFailed,
}

impl LocalFault {
    /// The local problem behind `error`, or `None` when nothing in its chain
    /// is known to be one.
    pub(crate) fn find(error: &anyhow::Error) -> Option<Self> {
        // The open-file limit first: it is usually the cause of a storage
        // error further out, such as `ProfileError::Io`.
        if error.chain().any(|cause| {
            cause
                .downcast_ref::<std::io::Error>()
                .is_some_and(is_open_file_limit)
        }) {
            return Some(Self::TooManyOpenFiles);
        }
        error
            .chain()
            .any(is_storage_failure)
            .then_some(Self::LocalStorageFailed)
    }

    pub(crate) fn code(self) -> ErrorCode {
        match self {
            Self::TooManyOpenFiles => codes::TOO_MANY_OPEN_FILES,
            Self::LocalStorageFailed => codes::LOCAL_STORAGE_FAILED,
        }
    }

    /// Puts the local problem's code on top of an `error` that has no code
    /// of its own, for the API to report.
    pub(crate) fn name(error: anyhow::Error) -> anyhow::Error {
        match Self::find(&error) {
            Some(fault) if ErrorCode::of(&error).is_none() => error.context(fault.code()),
            _ => error,
        }
    }
}

fn is_open_file_limit(error: &std::io::Error) -> bool {
    // `std` has no `ErrorKind` for these.
    #[cfg(unix)]
    const LIMITS: [i32; 2] = [libc::EMFILE, libc::ENFILE];
    // ERROR_TOO_MANY_OPEN_FILES and WSAEMFILE.
    #[cfg(windows)]
    const LIMITS: [i32; 2] = [4, 10024];
    error
        .raw_os_error()
        .is_some_and(|code| LIMITS.contains(&code))
}

fn is_storage_failure(cause: &(dyn std::error::Error + 'static)) -> bool {
    use std::io::ErrorKind;
    if let Some(error) = cause.downcast_ref::<std::io::Error>() {
        return matches!(
            error.kind(),
            ErrorKind::StorageFull | ErrorKind::QuotaExceeded | ErrorKind::ReadOnlyFilesystem
        );
    }
    // `Database` stands for every SQLite error the profile's reader or writer
    // met, a busy database too: the profile couldn't be used, not WeChat.
    if let Some(error) = cause.downcast_ref::<ProfileError>() {
        return matches!(
            error,
            ProfileError::Io(_) | ProfileError::Database | ProfileError::DatabaseOpen(_)
        );
    }
    wechat_store::is_sqlite_storage_failure(cause)
}

/// Why an account's worker or push connection stopped.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ConnectionFailure {
    AuthRequired,
    Local(LocalFault),
    Unavailable,
}

impl ConnectionFailure {
    pub(crate) fn of(error: &anyhow::Error) -> Self {
        if authentication_required(error) {
            return Self::AuthRequired;
        }
        LocalFault::find(error).map_or(Self::Unavailable, Self::Local)
    }

    /// The `reason` of `account.push`.
    pub(crate) fn reason(self) -> &'static str {
        match self {
            Self::AuthRequired => codes::AUTH_REQUIRED.as_str(),
            Self::Local(fault) => fault.code().as_str(),
            Self::Unavailable => "connection_unavailable",
        }
    }

    pub(crate) fn event(self) -> crate::AccountConnectionEvent {
        use crate::ConnectionState;
        let (state, code) = match self {
            Self::AuthRequired => (ConnectionState::AuthRequired, None),
            Self::Local(fault) => (ConnectionState::LocalError, Some(fault)),
            Self::Unavailable => (ConnectionState::ConnectionUnavailable, None),
        };
        crate::AccountConnectionEvent {
            authentication: None,
            code,
            renewal: None,
            service_code: None,
            source: None,
            state,
        }
    }
}

#[cfg(test)]
#[path = "local_fault_tests.rs"]
mod tests;
