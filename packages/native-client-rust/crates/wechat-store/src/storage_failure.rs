//! Which SQLite errors mean that this computer refused the daemon's files.

/// Whether `cause` is SQLite failing to open, read or write a database file:
/// the file can't be opened, the disk is full or read-only, or the file is
/// damaged. A busy database, a broken constraint or a query mistake isn't.
///
/// It looks at one error; callers walk the chain.
pub fn is_sqlite_storage_failure(cause: &(dyn std::error::Error + 'static)) -> bool {
    use rusqlite::ErrorCode;
    matches!(
        cause.downcast_ref::<rusqlite::Error>(),
        Some(rusqlite::Error::SqliteFailure(error, _))
            if matches!(
                error.code,
                ErrorCode::DatabaseCorrupt
                    | ErrorCode::NotADatabase
                    | ErrorCode::SystemIoFailure
                    | ErrorCode::DiskFull
                    | ErrorCode::CannotOpen
                    | ErrorCode::ReadOnly
            )
    )
}
