//! Whether osu! should get the pad's volume swipes (`HostStatus.osu_active`).
//! The pad then sends Alt+wheel (a plain wheel during a map) instead of the
//! system volume keys.
//!
//! - Windows: osu! is the foreground window (stable and lazer are both
//!   `osu!.exe`), so a swipe never sends Alt+wheel to another program.
//! - Linux: osu!lazer is running. Wayland has no portable way to ask which
//!   window has focus, so a swipe while another window is in front sends that
//!   window Alt+wheel.

use std::time::Duration;
use tokio::sync::watch;

/// A swipe right after switching to osu! should already reach it, and one
/// check costs well under a millisecond
pub const POLL_INTERVAL: Duration = Duration::from_millis(500);

/// Checks on a thread of its own and reports changes. Starts as `false`.
pub fn watch() -> watch::Receiver<bool> {
    let (tx, rx) = watch::channel(false);
    let spawned = std::thread::Builder::new()
        .name("osu-window".into())
        .spawn(move || {
            let mut finder = Finder::default();
            while !tx.is_closed() {
                let active = finder.osu_active();
                tx.send_if_modified(|current| {
                    let changed = *current != active;
                    *current = active;
                    changed
                });
                std::thread::sleep(POLL_INTERVAL);
            }
        });
    if let Err(e) = spawned {
        tracing::warn!(
            "Could not watch for osu!: {}; volume swipes set the system volume",
            e
        );
    }
    rx
}

/// osu!lazer's process name (`/proc/<pid>/comm`, newline-terminated): its
/// launcher binary is `osu!`, in the AppImage and in distro packages alike
pub fn is_lazer_comm(comm: &[u8]) -> bool {
    comm.strip_suffix(b"\n").unwrap_or(comm) == b"osu!"
}

/// The executable path of the foreground window's process is osu!'s
pub fn is_osu_exe(path: &str) -> bool {
    path.rsplit(['\\', '/'])
        .next()
        .is_some_and(|file| file.eq_ignore_ascii_case("osu!.exe"))
}

/// What the check keeps between two looks
#[derive(Default)]
struct Finder {
    /// Linux: `/proc/<pid>` of the lazer found last
    #[cfg(target_os = "linux")]
    lazer: Option<std::path::PathBuf>,
}

impl Finder {
    #[cfg(target_os = "linux")]
    fn osu_active(&mut self) -> bool {
        lazer_running(std::path::Path::new("/proc"), &mut self.lazer)
    }

    #[cfg(not(target_os = "linux"))]
    fn osu_active(&mut self) -> bool {
        osu_active()
    }
}

/// Whether lazer runs, by the process names under `proc_root`. The process
/// found last (`remembered`) is read alone while it is still lazer, so the
/// whole process list is read only while none runs.
#[cfg(target_os = "linux")]
fn lazer_running(proc_root: &std::path::Path, remembered: &mut Option<std::path::PathBuf>) -> bool {
    let is_lazer =
        |dir: &std::path::Path| std::fs::read(dir.join("comm")).is_ok_and(|c| is_lazer_comm(&c));
    if remembered.as_deref().is_some_and(is_lazer) {
        return true;
    }
    *remembered = std::fs::read_dir(proc_root).ok().and_then(|dir| {
        dir.flatten()
            .filter(|entry| {
                entry
                    .file_name()
                    .to_str()
                    .is_some_and(|n| n.bytes().all(|b| b.is_ascii_digit()))
            })
            .map(|entry| entry.path())
            .find(|path| is_lazer(path))
    });
    remembered.is_some()
}

#[cfg(windows)]
fn osu_active() -> bool {
    use windows_sys::Win32::Foundation::CloseHandle;
    use windows_sys::Win32::System::Threading::{
        OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32,
        PROCESS_QUERY_LIMITED_INFORMATION,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        GetForegroundWindow, GetWindowThreadProcessId,
    };

    // SAFETY: plain Win32 calls; the process handle is closed on every path
    // and the buffer length passed is the buffer's
    unsafe {
        let hwnd = GetForegroundWindow();
        if hwnd.is_null() {
            return false;
        }
        let mut pid = 0u32;
        GetWindowThreadProcessId(hwnd, &mut pid);
        if pid == 0 {
            return false;
        }
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if process.is_null() {
            return false;
        }
        let mut buf = [0u16; 1024];
        let mut len = buf.len() as u32;
        let ok =
            QueryFullProcessImageNameW(process, PROCESS_NAME_WIN32, buf.as_mut_ptr(), &mut len);
        CloseHandle(process);
        ok != 0 && is_osu_exe(&String::from_utf16_lossy(&buf[..len as usize]))
    }
}

#[cfg(not(any(target_os = "linux", windows)))]
fn osu_active() -> bool {
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lazer_is_found_by_its_process_name() {
        assert!(is_lazer_comm(b"osu!\n"));
        assert!(is_lazer_comm(b"osu!"));
        assert!(!is_lazer_comm(b"tosu\n"));
        assert!(!is_lazer_comm(b"osu!.exe\n"));
        assert!(!is_lazer_comm(b"osu\n"));
    }

    /// The process found last is looked at alone until it is gone; only then
    /// is every process listed again
    #[cfg(target_os = "linux")]
    #[test]
    fn a_found_lazer_is_followed_by_its_pid() {
        let root = tempfile::tempdir().unwrap();
        let proc_dir = |pid: &str, comm: &str| {
            let dir = root.path().join(pid);
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(dir.join("comm"), comm).unwrap();
        };
        proc_dir("1", "systemd\n");
        proc_dir("4242", "osu!\n");
        std::fs::create_dir_all(root.path().join("self")).unwrap();

        let mut remembered = None;
        assert!(lazer_running(root.path(), &mut remembered));
        assert_eq!(remembered, Some(root.path().join("4242")));
        // Another lazer appearing is not looked for while this one runs
        proc_dir("5000", "osu!\n");
        std::fs::remove_dir_all(root.path().join("5000")).unwrap();
        assert!(lazer_running(root.path(), &mut remembered));
        // Gone: a full look finds nothing and forgets it
        std::fs::remove_dir_all(root.path().join("4242")).unwrap();
        assert!(!lazer_running(root.path(), &mut remembered));
        assert_eq!(remembered, None);
    }

    #[test]
    fn osu_exe_is_matched_by_file_name() {
        assert!(is_osu_exe(
            r"C:\Users\me\AppData\Local\osulazer\current\osu!.exe"
        ));
        assert!(is_osu_exe(r"D:\Games\osu!\OSU!.EXE"));
        assert!(!is_osu_exe(r"C:\tosu\tosu.exe"));
        assert!(!is_osu_exe(r"C:\Games\osu!\osu!.exe.bak"));
        assert!(!is_osu_exe(""));
    }
}
