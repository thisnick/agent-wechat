//! Spawns detached background `wx` child processes without leaking the caller's
//! standard I/O pipe handles on Windows.

use std::{
    io,
    process::{Child, Command},
};

/// Detaches `command` and spawns it.
///
/// Callers must configure `stdin`, `stdout`, and `stderr` explicitly on
/// `command` (such as `Stdio::null()` and a private log file).
///
/// On Windows, `std::process::Command::spawn` calls `CreateProcessW` with
/// `bInheritHandles = TRUE` so the child receives its configured `Stdio`
/// handles (such as `daemon.log` and `NUL`). If the parent `wx` invocation had
/// its own standard handles attached to inheritable pipes (for example from
/// `Command::output()`, PowerShell, Node `spawnSync`, or a shell pipeline),
/// the detached background process would otherwise inherit those pipe write
/// handles and block the caller waiting for EOF until the daemon stops.
///
/// Clearing `HANDLE_FLAG_INHERIT` on this process's own standard handles only
/// for the duration of the detached `spawn()` call prevents the background
/// process from inheriting the caller's pipes while keeping the child's own
/// configured `Stdio` log handles working and leaving other child spawns
/// unchanged. Linux and macOS keep existing `detach` + `spawn` behavior.
pub(crate) fn spawn(command: &mut Command) -> io::Result<Child> {
    wechat_platform::detach(command);
    #[cfg(not(windows))]
    {
        command.spawn()
    }
    #[cfg(windows)]
    {
        windows_spawn(command)
    }
}

#[cfg(windows)]
fn windows_spawn(command: &mut Command) -> io::Result<Child> {
    use std::sync::Mutex;
    use windows_sys::Win32::{
        Foundation::{
            GetHandleInformation, SetHandleInformation, HANDLE, HANDLE_FLAG_INHERIT,
            INVALID_HANDLE_VALUE,
        },
        System::Console::{GetStdHandle, STD_ERROR_HANDLE, STD_INPUT_HANDLE, STD_OUTPUT_HANDLE},
    };

    // Serialize concurrent `detached::spawn` calls so one call cannot read an
    // already-cleared inherit bit or restore `HANDLE_FLAG_INHERIT` before
    // another call's `CreateProcessW` completes.
    static STDIO_INHERIT_LOCK: Mutex<()> = Mutex::new(());

    struct StdHandleInheritGuard {
        saved: Vec<(HANDLE, u32)>,
    }

    impl StdHandleInheritGuard {
        fn clear() -> Self {
            let mut saved = Vec::with_capacity(3);
            for id in [STD_INPUT_HANDLE, STD_OUTPUT_HANDLE, STD_ERROR_HANDLE] {
                let handle = unsafe { GetStdHandle(id) };
                if handle.is_null()
                    || handle == INVALID_HANDLE_VALUE
                    || saved.iter().any(|(existing, _)| *existing == handle)
                {
                    continue;
                }
                let mut flags: u32 = 0;
                if unsafe { GetHandleInformation(handle, &mut flags) } == 0 {
                    continue;
                }
                if flags & HANDLE_FLAG_INHERIT != 0
                    && unsafe { SetHandleInformation(handle, HANDLE_FLAG_INHERIT, 0) } != 0
                {
                    saved.push((handle, flags & HANDLE_FLAG_INHERIT));
                }
            }
            Self { saved }
        }
    }

    impl Drop for StdHandleInheritGuard {
        fn drop(&mut self) {
            for &(handle, original_inherit) in &self.saved {
                let _ =
                    unsafe { SetHandleInformation(handle, HANDLE_FLAG_INHERIT, original_inherit) };
            }
        }
    }

    let _lock = STDIO_INHERIT_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let _guard = StdHandleInheritGuard::clear();
    command.spawn()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Stdio;

    #[test]
    fn spawn_propagates_error_and_restores_std_handle_flags() {
        #[cfg(windows)]
        let before = {
            use windows_sys::Win32::{
                Foundation::{GetHandleInformation, INVALID_HANDLE_VALUE},
                System::Console::{
                    GetStdHandle, STD_ERROR_HANDLE, STD_INPUT_HANDLE, STD_OUTPUT_HANDLE,
                },
            };
            [STD_INPUT_HANDLE, STD_OUTPUT_HANDLE, STD_ERROR_HANDLE].map(|id| {
                let handle = unsafe { GetStdHandle(id) };
                if handle.is_null() || handle == INVALID_HANDLE_VALUE {
                    return None;
                }
                let mut flags = 0u32;
                (unsafe { GetHandleInformation(handle, &mut flags) } != 0).then_some(flags)
            })
        };

        let mut missing = Command::new("agent-wechat-nonexistent-executable-for-test");
        missing
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        assert!(spawn(&mut missing).is_err());

        #[cfg(windows)]
        {
            use windows_sys::Win32::{
                Foundation::{GetHandleInformation, INVALID_HANDLE_VALUE},
                System::Console::{
                    GetStdHandle, STD_ERROR_HANDLE, STD_INPUT_HANDLE, STD_OUTPUT_HANDLE,
                },
            };
            let after = [STD_INPUT_HANDLE, STD_OUTPUT_HANDLE, STD_ERROR_HANDLE].map(|id| {
                let handle = unsafe { GetStdHandle(id) };
                if handle.is_null() || handle == INVALID_HANDLE_VALUE {
                    return None;
                }
                let mut flags = 0u32;
                (unsafe { GetHandleInformation(handle, &mut flags) } != 0).then_some(flags)
            });
            assert_eq!(before, after);
        }
    }
}
