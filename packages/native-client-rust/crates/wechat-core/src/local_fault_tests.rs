use super::*;
use anyhow::Error;
use std::io;
use wechat_protocol::transport::TransportError;

/// The error this system gives for having no file descriptor left.
fn no_descriptor_left() -> io::Error {
    let code = if cfg!(windows) { 10024 } else { libc::EMFILE };
    io::Error::from_raw_os_error(code)
}

fn sqlite(code: i32) -> Error {
    rusqlite::Error::SqliteFailure(rusqlite::ffi::Error::new(code), None).into()
}

#[test]
fn an_open_file_limit_is_found_wherever_it_is_in_the_chain() {
    for error in [
        no_descriptor_left().into(),
        Error::new(no_descriptor_left()).context("opening a file failed"),
        // The limit wins over the storage error it caused.
        ProfileError::Io(no_descriptor_left()).into(),
        Error::new(ProfileError::Io(no_descriptor_left())).context("profile_io_failed"),
    ] {
        assert_eq!(
            LocalFault::find(&error),
            Some(LocalFault::TooManyOpenFiles),
            "{error:?}"
        );
    }
}

#[test]
fn storage_that_refuses_the_daemon_is_a_local_fault() {
    for error in [
        io::Error::from(io::ErrorKind::StorageFull).into(),
        io::Error::from(io::ErrorKind::ReadOnlyFilesystem).into(),
        ProfileError::Io(io::ErrorKind::NotFound.into()).into(),
        ProfileError::Database.into(),
        Error::new(ProfileError::DatabaseOpen("contact/contact.db".into())).context("reading"),
        sqlite(rusqlite::ffi::SQLITE_CANTOPEN),
        sqlite(rusqlite::ffi::SQLITE_IOERR_READ),
        sqlite(rusqlite::ffi::SQLITE_FULL).context("saving"),
    ] {
        assert_eq!(
            LocalFault::find(&error),
            Some(LocalFault::LocalStorageFailed),
            "{error:?}"
        );
    }
}

/// A connection that a server refused, as the system reports it. The network
/// errors are `io::Error`s too, so the type alone doesn't tell them apart.
fn refused_connection() -> io::Error {
    let code = if cfg!(windows) {
        10061
    } else {
        libc::ECONNREFUSED
    };
    let error = io::Error::from_raw_os_error(code);
    assert_eq!(error.kind(), io::ErrorKind::ConnectionRefused);
    error
}

#[test]
fn network_and_other_errors_are_not_local_faults() {
    for error in [
        refused_connection().into(),
        Error::new(refused_connection()).context("request failed"),
        io::Error::from(io::ErrorKind::TimedOut).into(),
        io::Error::from(io::ErrorKind::UnexpectedEof).into(),
        TransportError::Disconnected.into(),
        // Not a storage failure: the profile is changing, or a query is busy.
        ProfileError::SourceChanged.into(),
        sqlite(rusqlite::ffi::SQLITE_BUSY),
        rusqlite::Error::QueryReturnedNoRows.into(),
        // Text is never evidence.
        anyhow::anyhow!("Too many open files (os error 24)"),
        anyhow::anyhow!("too_many_open_files"),
    ] {
        assert_eq!(LocalFault::find(&error), None, "{error:?}");
        assert_eq!(
            ConnectionFailure::of(&error),
            ConnectionFailure::Unavailable,
            "{error:?}"
        );
    }
}

#[test]
fn a_rejected_session_is_reported_before_a_local_fault() {
    let error = Error::new(no_descriptor_left()).context(codes::AUTH_REQUIRED);
    assert_eq!(
        ConnectionFailure::of(&error),
        ConnectionFailure::AuthRequired
    );
}

#[test]
fn a_fault_is_sent_under_the_name_of_its_code() {
    for fault in [LocalFault::TooManyOpenFiles, LocalFault::LocalStorageFailed] {
        let failure = ConnectionFailure::Local(fault);
        assert_eq!(failure.reason(), fault.code().as_str());
        let event = serde_json::to_value(failure.event()).unwrap();
        assert_eq!(
            event,
            serde_json::json!({"state": "local_error", "code": fault.code().as_str()})
        );
    }
    let event = serde_json::to_value(ConnectionFailure::Unavailable.event()).unwrap();
    assert_eq!(
        event,
        serde_json::json!({"state": "connection_unavailable"})
    );
}

#[test]
fn naming_a_fault_keeps_an_error_that_has_a_code() {
    let named = LocalFault::name(no_descriptor_left().into());
    assert!(codes::TOO_MANY_OPEN_FILES.is(&named));
    let coded = Error::new(no_descriptor_left()).context(codes::PROFILE_KEYS_MISSING);
    assert!(codes::PROFILE_KEYS_MISSING.is(&LocalFault::name(coded)));
    let other = LocalFault::name(refused_connection().into());
    assert_eq!(ErrorCode::of(&other), None);
}
