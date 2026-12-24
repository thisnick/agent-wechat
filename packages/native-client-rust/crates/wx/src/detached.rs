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
        windows_impl::spawn(command)
    }
}

#[cfg(windows)]
mod windows_impl {
    use std::{
        io,
        process::{Child, Command},
        sync::Mutex,
    };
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

    pub(super) struct HandleInheritGuard {
        saved: Vec<(HANDLE, u32)>,
    }

    impl HandleInheritGuard {
        pub(super) fn clear_handles(handles: &[HANDLE]) -> Self {
            let mut saved = Vec::with_capacity(handles.len());
            for &handle in handles {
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

    impl Drop for HandleInheritGuard {
        fn drop(&mut self) {
            for &(handle, original_inherit) in &self.saved {
                let _ =
                    unsafe { SetHandleInformation(handle, HANDLE_FLAG_INHERIT, original_inherit) };
            }
        }
    }

    pub(super) fn spawn(command: &mut Command) -> io::Result<Child> {
        spawn_clearing(command, || {
            [STD_INPUT_HANDLE, STD_OUTPUT_HANDLE, STD_ERROR_HANDLE]
                .map(|id| unsafe { GetStdHandle(id) })
        })
    }

    pub(super) fn spawn_clearing<const N: usize>(
        command: &mut Command,
        handles: impl FnOnce() -> [HANDLE; N],
    ) -> io::Result<Child> {
        let _lock = STDIO_INHERIT_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let _guard = HandleInheritGuard::clear_handles(&handles());
        command.spawn()
    }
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

    #[cfg(windows)]
    #[test]
    fn windows_spawn_clears_and_restores_real_inheritable_handle() {
        use std::os::windows::io::AsRawHandle;
        use windows_sys::Win32::Foundation::{
            GetHandleInformation, SetHandleInformation, HANDLE, HANDLE_FLAG_INHERIT,
            INVALID_HANDLE_VALUE,
        };

        fn handle_flags(handle: HANDLE) -> u32 {
            let mut flags = 0u32;
            assert_ne!(
                unsafe { GetHandleInformation(handle, &mut flags) },
                0,
                "GetHandleInformation should succeed on open temporary file handle"
            );
            flags
        }

        let inheritable_file = tempfile::tempfile().expect("create inheritable temp file");
        let non_inheritable_file = tempfile::tempfile().expect("create non-inheritable temp file");
        let inheritable: HANDLE = inheritable_file.as_raw_handle();
        let non_inheritable: HANDLE = non_inheritable_file.as_raw_handle();

        assert_ne!(
            unsafe { SetHandleInformation(inheritable, HANDLE_FLAG_INHERIT, HANDLE_FLAG_INHERIT) },
            0,
            "mark test handle inheritable"
        );
        assert_ne!(
            unsafe { SetHandleInformation(non_inheritable, HANDLE_FLAG_INHERIT, 0) },
            0,
            "clear inherit flag on control handle"
        );
        assert_eq!(
            handle_flags(inheritable) & HANDLE_FLAG_INHERIT,
            HANDLE_FLAG_INHERIT
        );
        assert_eq!(handle_flags(non_inheritable) & HANDLE_FLAG_INHERIT, 0);

        // Guard clears HANDLE_FLAG_INHERIT while held (ignoring null, invalid, and
        // duplicate handles such as redirected 2>&1 stdio) and restores it on drop.
        {
            let _guard = windows_impl::HandleInheritGuard::clear_handles(&[
                std::ptr::null_mut(),
                INVALID_HANDLE_VALUE,
                inheritable,
                inheritable,
                non_inheritable,
            ]);
            assert_eq!(
                handle_flags(inheritable) & HANDLE_FLAG_INHERIT,
                0,
                "guard must clear HANDLE_FLAG_INHERIT while held"
            );
            assert_eq!(
                handle_flags(non_inheritable) & HANDLE_FLAG_INHERIT,
                0,
                "control handle must stay non-inheritable while guard is held"
            );
        }
        assert_eq!(
            handle_flags(inheritable) & HANDLE_FLAG_INHERIT,
            HANDLE_FLAG_INHERIT,
            "dropping guard must restore HANDLE_FLAG_INHERIT"
        );
        assert_eq!(
            handle_flags(non_inheritable) & HANDLE_FLAG_INHERIT,
            0,
            "dropping guard must keep control handle non-inheritable"
        );

        // Spawn error path must still restore HANDLE_FLAG_INHERIT on the real handle.
        let mut missing = Command::new("agent-wechat-nonexistent-executable-for-test");
        missing
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        assert!(windows_impl::spawn_clearing(&mut missing, || [
            inheritable,
            inheritable,
            non_inheritable,
        ])
        .is_err());
        assert_eq!(
            handle_flags(inheritable) & HANDLE_FLAG_INHERIT,
            HANDLE_FLAG_INHERIT,
            "failed spawn must restore HANDLE_FLAG_INHERIT"
        );
        assert_eq!(
            handle_flags(non_inheritable) & HANDLE_FLAG_INHERIT,
            0,
            "failed spawn must not mark control handle inheritable"
        );
    }
}
