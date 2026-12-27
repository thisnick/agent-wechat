//! Raises the daemon's limit on open files at startup.

/// Open files the daemon asks for. Each account keeps up to four sets of open
/// readers, two connections per profile database in each. With one account
/// that had a new profile of 12 databases, the whole daemon settled at 268 open
/// files. This is macOS's `OPEN_MAX`, the most its `setrlimit` promises to
/// accept.
#[cfg(unix)]
const WANTED: libc::rlim_t = 10_240;

/// Raises this process's soft limit on open files to [`WANTED`], or to its hard
/// limit if that is lower. Apps started from the macOS desktop, and what they
/// start, get a soft limit of 256. A daemon that reaches its limit can't open
/// its databases or accept another connection.
#[cfg(unix)]
pub fn raise_limit() -> std::io::Result<()> {
    let mut limit = libc::rlimit {
        rlim_cur: 0,
        rlim_max: 0,
    };
    // SAFETY: `limit` is a valid `rlimit` for both calls, which only read or
    // fill it.
    if unsafe { libc::getrlimit(libc::RLIMIT_NOFILE, &mut limit) } != 0 {
        return Err(std::io::Error::last_os_error());
    }
    let raised = raised(limit.rlim_cur, limit.rlim_max);
    if raised == limit.rlim_cur {
        return Ok(());
    }
    limit.rlim_cur = raised;
    if unsafe { libc::setrlimit(libc::RLIMIT_NOFILE, &limit) } != 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(())
}

/// Windows has no such limit on the handles the daemon uses.
#[cfg(not(unix))]
pub fn raise_limit() -> std::io::Result<()> {
    Ok(())
}

/// The soft limit to set. It never lowers one, and `RLIM_INFINITY` is the
/// largest value on the platforms we support, so it needs no special case.
#[cfg(unix)]
fn raised(soft: libc::rlim_t, hard: libc::rlim_t) -> libc::rlim_t {
    soft.max(WANTED.min(hard))
}

#[cfg(all(unix, test))]
mod tests {
    use super::*;

    #[test]
    fn raises_a_low_limit_within_the_hard_limit_and_never_lowers_one() {
        assert_eq!(raised(256, libc::RLIM_INFINITY), WANTED);
        assert_eq!(raised(1024, 4096), 4096);
        assert_eq!(raised(65_536, 1_048_576), 65_536);
        assert_eq!(
            raised(libc::RLIM_INFINITY, libc::RLIM_INFINITY),
            libc::RLIM_INFINITY
        );
    }
}
