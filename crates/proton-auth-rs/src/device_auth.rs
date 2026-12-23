//! Asking the system whether the person at the screen may go on: polkit on
//! Linux, Windows Hello on Windows (feature `device-auth`).
//!
//! This keeps people out, not programs: a program that runs as the same user
//! can ask the credential store itself.

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum AuthError {
    #[error("System authentication was canceled.")]
    Canceled,
    #[error("System authentication was denied.")]
    Denied,
    #[error("System authentication timed out.")]
    TimedOut,
    /// The system cannot ask at all. Whether to go on without is the app's
    /// decision.
    #[cfg_attr(
        not(target_os = "windows"),
        error(
            "System authentication is unavailable. Check that the polkit policy and a desktop authentication agent are installed."
        )
    )]
    #[cfg_attr(
        target_os = "windows",
        error("Windows Hello is unavailable. Set it up in Windows sign-in options.")
    )]
    Unavailable,
}

#[cfg(target_os = "linux")]
pub use polkit::{Subject, authenticate};

#[cfg(target_os = "linux")]
mod polkit {
    use std::os::unix::fs::MetadataExt as _;
    use std::{io, process::Stdio, time::Duration};

    use super::AuthError;

    /// The process polkit is asked about.
    pub struct Subject {
        pid: u32,
        start_time: u64,
        uid: u32,
    }

    /// Ask for the person using this process. `action` is an action ID from an
    /// installed polkit policy.
    pub async fn authenticate(action: &str) -> Result<(), AuthError> {
        let uid = std::fs::metadata("/proc/self")
            .map_err(|_| AuthError::Unavailable)?
            .uid();
        Subject::new(std::process::id(), uid)?
            .authenticate(action)
            .await
    }

    impl Subject {
        /// Another process, for a daemon that asks on behalf of its client.
        /// Take both numbers from the operating system, not from the client.
        ///
        /// The start time is recorded too, so that a later process with the
        /// same number is not taken for this one.
        pub fn new(pid: u32, uid: u32) -> Result<Self, AuthError> {
            let stat = std::fs::read_to_string(format!("/proc/{pid}/stat"))
                .map_err(|_| AuthError::Unavailable)?;
            let start_time = start_time(&stat).ok_or(AuthError::Unavailable)?;
            Ok(Self {
                pid,
                start_time,
                uid,
            })
        }

        pub async fn authenticate(self, action: &str) -> Result<(), AuthError> {
            let subject = format!("{},{},{}", self.pid, self.start_time, self.uid);
            let mut check = tokio::process::Command::new("pkcheck");
            check
                .args([
                    "--action-id",
                    action,
                    "--process",
                    &subject,
                    "--allow-user-interaction",
                ])
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .kill_on_drop(true);
            let status = tokio::time::timeout(Duration::from_secs(120), check.status())
                .await
                .map_err(|_| AuthError::TimedOut)?
                .map_err(|error| {
                    if error.kind() != io::ErrorKind::NotFound {
                        tracing::debug!(%error, "Could not run pkcheck");
                    }
                    AuthError::Unavailable
                })?;
            match status.code() {
                Some(0) => Ok(()),
                Some(1) => Err(AuthError::Denied),
                Some(3) => Err(AuthError::Canceled),
                _ => Err(AuthError::Unavailable),
            }
        }
    }

    /// Field 22, in clock ticks since boot. Field 2, the process name, can
    /// contain spaces and parentheses.
    fn start_time(stat: &str) -> Option<u64> {
        let (_, fields) = stat.rsplit_once(')')?;
        fields.split_whitespace().nth(19)?.parse().ok()
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn a_process_name_cannot_shift_the_start_time() {
            let stat = "42 (a) b (c) S 1 2 3 4 5 6 7 8 9 10 11 12 13 14 15 16 17 18 777 20 21";
            assert_eq!(start_time(stat), Some(777));
            assert_eq!(start_time("42 (short) S 1"), None);
            assert!(Subject::new(std::process::id(), 0).is_ok());
        }
    }
}

/// Show the Windows Hello prompt over the window `hwnd` and wait for the
/// answer, so call it on a thread that may block. `reason` is shown.
#[cfg(target_os = "windows")]
#[allow(unsafe_code)]
pub fn authenticate(hwnd: isize, reason: &str) -> Result<(), AuthError> {
    use windows::Security::Credentials::UI::{UserConsentVerificationResult, UserConsentVerifier};
    use windows::Win32::Foundation::HWND;
    use windows::Win32::System::WinRT::{
        IUserConsentVerifierInterop, RO_INIT_MULTITHREADED, RoInitialize, RoUninitialize,
    };
    use windows::core::{HSTRING, factory};
    use windows_future::IAsyncOperation;

    struct Apartment;
    impl Drop for Apartment {
        fn drop(&mut self) {
            // SAFETY: dropped on the thread that initialized WinRT.
            unsafe { RoUninitialize() };
        }
    }

    let ask = || -> windows::core::Result<UserConsentVerificationResult> {
        // SAFETY: balanced by the guard, on this same thread.
        unsafe { RoInitialize(RO_INIT_MULTITHREADED) }?;
        let _apartment = Apartment;
        let verifier = factory::<UserConsentVerifier, IUserConsentVerifierInterop>()?;
        // SAFETY: Windows checks the window handle, and owns the prompt and
        // the returned operation.
        let operation: IAsyncOperation<UserConsentVerificationResult> = unsafe {
            verifier.RequestVerificationForWindowAsync(
                HWND(hwnd as *mut std::ffi::c_void),
                &HSTRING::from(reason),
            )
        }?;
        operation.join()
    };
    match ask() {
        Ok(UserConsentVerificationResult::Verified) => Ok(()),
        Ok(UserConsentVerificationResult::Canceled) => Err(AuthError::Canceled),
        Ok(
            UserConsentVerificationResult::RetriesExhausted
            | UserConsentVerificationResult::DeviceBusy,
        ) => Err(AuthError::Denied),
        _ => Err(AuthError::Unavailable),
    }
}
