//! Named pipe transport.
//!
//! A `NamedPipeServer` is consumed by the client that connects to it, so the
//! accept loop cannot have the Unix shape: every accepted connection has to be
//! replaced by a freshly created instance (§W0-1.4). [`IpcListener`] keeps one
//! unconnected instance ready at all times, which also keeps the pipe name
//! alive between clients.
//!
//! A pipe created with default security is reachable by every process on the
//! machine, across sessions. Every instance is therefore created with a DACL
//! granting the creating user and `SYSTEM` and nobody else, so the 0700/0600
//! guarantee the Unix socket has (§P2-6) is not silently weakened (§W0-2).
//!
//! Pipe names are machine-wide and this one is predictable, so another account
//! can create it first. A client therefore checks who owns the pipe it opened
//! before it says a word, as the Unix client checks the peer's uid, and the
//! daemon tells "my other instance has the name" from "someone else took it"
//! the same way (D6-03).

use crate::IpcError;
use std::ffi::{OsStr, OsString};
use std::os::windows::fs::OpenOptionsExt;
use std::os::windows::io::AsRawHandle;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant};
use tokio::net::windows::named_pipe::{
    ClientOptions, NamedPipeClient, NamedPipeServer, ServerOptions,
};
use windows_sys::Win32::Foundation::{
    CloseHandle, LocalFree, ERROR_ACCESS_DENIED, ERROR_PIPE_BUSY, HANDLE,
};
use windows_sys::Win32::Security::Authorization::{
    ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW, GetSecurityInfo,
    SDDL_REVISION_1, SE_KERNEL_OBJECT,
};
use windows_sys::Win32::Security::{
    GetTokenInformation, TokenUser, OWNER_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR, PSID,
    SECURITY_ATTRIBUTES, TOKEN_QUERY, TOKEN_USER,
};
use windows_sys::Win32::Storage::FileSystem::SECURITY_IDENTIFICATION;
use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

/// Client end of an IPC connection.
pub type IpcStream = NamedPipeClient;
/// Server end of an accepted IPC connection.
pub type IpcServerStream = NamedPipeServer;

/// How long a client retries while every pipe instance is busy. The daemon
/// creates the replacement instance immediately after a client connects, so
/// the window this covers is microseconds wide.
const PIPE_BUSY_TIMEOUT: Duration = Duration::from_secs(1);
const PIPE_BUSY_RETRY_INTERVAL: Duration = Duration::from_millis(20);

/// Resolves the standard pipe name, one pipe per user (§W0-1.3).
///
/// The SID mirrors the per-uid socket directory on Unix, so two users logged
/// into one machine get separate pipes.
pub fn get_socket_path() -> PathBuf {
    let sid = current_user_sid().unwrap_or_else(|| {
        tracing::warn!(
            "Could not resolve the current user SID; falling back to a shared pipe name"
        );
        "default".to_string()
    });
    PathBuf::from(format!(r"\\.\pipe\opad-ipc-{}", sid))
}

/// Opens a client connection to the daemon, without handshaking
pub async fn connect<P: AsRef<Path>>(path: P) -> Result<IpcStream, IpcError> {
    let addr = path.as_ref().as_os_str().to_os_string();
    let deadline = Instant::now() + PIPE_BUSY_TIMEOUT;
    loop {
        match ClientOptions::new().open(&addr) {
            Ok(client) => {
                check_pipe_owner(client.as_raw_handle() as HANDLE, path.as_ref())
                    .map_err(IpcError::NotConnected)?;
                return Ok(client);
            }
            // Every instance is taken and the daemon has not finished creating
            // the next one: that is contention, not an absent daemon.
            Err(e)
                if e.raw_os_error() == Some(ERROR_PIPE_BUSY as i32)
                    && Instant::now() < deadline =>
            {
                tokio::time::sleep(PIPE_BUSY_RETRY_INTERVAL).await;
            }
            Err(e) => {
                return Err(IpcError::NotConnected(format!(
                    "Failed to connect to {}: {}",
                    path.as_ref().display(),
                    e
                )))
            }
        }
    }
}

/// Accepts client connections for the daemon
#[derive(Debug)]
pub struct IpcListener {
    addr: OsString,
    /// The pipe DACL in SDDL form, converted afresh for every instance
    security: Vec<u16>,
    /// The instance the next client will land on, created ahead of time
    next: Mutex<Option<NamedPipeServer>>,
}

impl IpcListener {
    /// Waits for the next client connection. A client that opened the pipe
    /// and closed it before this call, as a second daemon does to learn whose
    /// pipe this is (`name_taken`), is returned like any other: its stream
    /// reads end-of-file at once.
    pub async fn accept(&self) -> Result<IpcServerStream, IpcError> {
        let server = match self.next.lock().expect("pipe instance mutex").take() {
            Some(s) => s,
            None => create_instance(&self.addr, &self.security, false)?,
        };
        // If this future is dropped mid-wait the unconnected instance goes back
        // into `next`, so the pipe name keeps a listener (`connect` is cancel
        // safe: no connection is lost by dropping it).
        let mut pending = PendingInstance {
            slot: &self.next,
            server: Some(server),
        };
        let connected = pending.server.as_ref().expect("set above").connect().await;
        let server = pending.server.take().expect("set above");
        drop(pending);

        if let Err(e) = connected {
            // This instance is spent; keep the name listening for the next client
            drop(server);
            self.replenish();
            return Err(e.into());
        }

        // This instance now belongs to the client; the name needs another one.
        // Failing to make it must not cost the client that just connected: the
        // next accept() creates one lazily.
        self.replenish();
        Ok(server)
    }

    /// Makes sure an unconnected instance is waiting under the pipe name
    fn replenish(&self) {
        let mut next = self.next.lock().expect("pipe instance mutex");
        if next.is_some() {
            return;
        }
        match create_instance(&self.addr, &self.security, false) {
            Ok(instance) => *next = Some(instance),
            Err(e) => tracing::warn!(
                "Could not create the next IPC pipe instance ({}); retrying on the next accept",
                e
            ),
        }
    }
}

/// An instance waiting for a client, handed back to the listener if the wait
/// is abandoned
struct PendingInstance<'a> {
    slot: &'a Mutex<Option<NamedPipeServer>>,
    server: Option<NamedPipeServer>,
}

impl Drop for PendingInstance<'_> {
    fn drop(&mut self) {
        if let Some(server) = self.server.take() {
            let mut next = self.slot.lock().expect("pipe instance mutex");
            if next.is_none() {
                *next = Some(server);
            }
        }
    }
}

/// Creates the listener with a hardened DACL and claims the pipe name (§W0-2)
pub fn create_listener<P: AsRef<Path>>(path: P) -> Result<IpcListener, IpcError> {
    let addr = path.as_ref().as_os_str().to_os_string();
    let security = wide(&pipe_security_sddl()?);
    // `first_pipe_instance(true)` makes a second daemon fail loudly rather than
    // squatting the name: the Windows half of the single-daemon guarantee.
    let first = match create_instance(&addr, &security, true) {
        Err(IpcError::AlreadyRunning) => return Err(name_taken(path.as_ref())),
        other => other?,
    };
    Ok(IpcListener {
        addr,
        security,
        next: Mutex::new(Some(first)),
    })
}

/// Why the pipe name could not be claimed: this user's daemon has it, or
/// another account does. Only the first is "already running"; the second
/// would otherwise make the daemon exit as if all were well while the app
/// finds no daemon it accepts.
fn name_taken(addr: &Path) -> IpcError {
    // Opened as a plain client and closed again: the daemon on the other end
    // sees a connection that never says hello. The server may identify this
    // process and no more, as tokio's client asks too.
    let opened = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .security_qos_flags(SECURITY_IDENTIFICATION)
        .open(addr);
    match opened {
        Ok(pipe) => match check_pipe_owner(pipe.as_raw_handle() as HANDLE, addr) {
            Ok(()) => IpcError::AlreadyRunning,
            Err(why) => IpcError::Io(std::io::Error::new(
                std::io::ErrorKind::PermissionDenied,
                why,
            )),
        },
        // Every instance is taken: there is a server, and who it is cannot be
        // asked. The app's clients ask for themselves before they trust it.
        Err(e) if e.raw_os_error() == Some(ERROR_PIPE_BUSY as i32) => IpcError::AlreadyRunning,
        Err(e) => IpcError::Io(std::io::Error::new(
            e.kind(),
            format!(
                "{} is taken and cannot be opened ({e}): it is not this user's OPad",
                addr.display()
            ),
        )),
    }
}

/// SYSTEM and the Administrators group. Whoever creates objects as one of
/// them can already do anything to this user's processes, so refusing their
/// pipe protects nothing, and a daemon started elevated may own its pipe as
/// Administrators.
const TRUSTED_OWNERS: [&str; 2] = ["S-1-5-18", "S-1-5-32-544"];

/// Whether a pipe owned by `owner` is one `user`'s app may talk to
fn owner_may_serve(owner: &str, user: &str) -> bool {
    owner == user || TRUSTED_OWNERS.contains(&owner)
}

/// Refuses a pipe that another account created under this user's pipe name.
/// The owner of a pipe is whoever created its first instance, and only an
/// administrator can set it to someone else.
fn check_pipe_owner(pipe: HANDLE, addr: &Path) -> Result<(), String> {
    let user = current_user_sid().ok_or_else(|| {
        format!(
            "Cannot tell which user this is, so not who serves {}",
            addr.display()
        )
    })?;
    let owner = pipe_owner_sid(pipe)
        .map_err(|e| format!("Cannot tell who serves {}: {e}", addr.display()))?;
    if owner_may_serve(&owner, &user) {
        Ok(())
    } else {
        Err(format!(
            "{} is served by another account ({owner}), not this user's OPad",
            addr.display()
        ))
    }
}

/// The SID that owns the pipe behind an open handle to either end of it
fn pipe_owner_sid(pipe: HANDLE) -> std::io::Result<String> {
    let mut owner: PSID = std::ptr::null_mut();
    let mut descriptor: PSECURITY_DESCRIPTOR = std::ptr::null_mut();
    // SAFETY: `pipe` is an open handle, the out-pointers are valid, and
    // `owner` points into `descriptor`, which is freed only after its use.
    unsafe {
        let status = GetSecurityInfo(
            pipe,
            SE_KERNEL_OBJECT,
            OWNER_SECURITY_INFORMATION,
            &mut owner,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            &mut descriptor,
        );
        if status != 0 {
            return Err(std::io::Error::from_raw_os_error(status as i32));
        }
        let sid = sid_string(owner);
        LocalFree(descriptor.cast());
        sid.ok_or_else(|| std::io::Error::other("the pipe has no readable owner"))
    }
}

/// The DACL applied to every pipe instance, in SDDL form.
///
/// `D:P` is a protected DACL (it inherits nothing), followed by one full-access
/// ACE for `SYSTEM` and one for the calling user. No other trustee is named, so
/// no other account — including an administrator on another session — can open
/// the pipe without first taking ownership.
pub fn pipe_security_sddl() -> Result<String, IpcError> {
    let sid = current_user_sid().ok_or_else(|| {
        IpcError::Io(std::io::Error::new(
            std::io::ErrorKind::PermissionDenied,
            "Could not resolve the current user SID, refusing to create an unrestricted pipe",
        ))
    })?;
    Ok(format!("D:P(A;;GA;;;SY)(A;;GA;;;{})", sid))
}

/// A named pipe instance only the current user and SYSTEM can open, for other
/// pipes the app owns (the GUI's single-instance pipe) to get the same DACL
/// as the daemon's.
pub fn create_private_pipe(addr: &OsStr, first: bool) -> Result<NamedPipeServer, IpcError> {
    let sddl = wide(&pipe_security_sddl()?);
    create_instance(addr, &sddl, first)
}

fn create_instance(
    addr: &OsStr,
    security: &[u16],
    first: bool,
) -> Result<NamedPipeServer, IpcError> {
    let descriptor = security_descriptor(security)?;
    let mut attributes = SECURITY_ATTRIBUTES {
        nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
        lpSecurityDescriptor: descriptor,
        bInheritHandle: 0,
    };

    // SAFETY: `attributes` is a fully initialised SECURITY_ATTRIBUTES that
    // outlives the call, and its descriptor is valid until the LocalFree below.
    let server = unsafe {
        ServerOptions::new()
            .first_pipe_instance(first)
            .create_with_security_attributes_raw(
                addr,
                &mut attributes as *mut SECURITY_ATTRIBUTES as *mut std::ffi::c_void,
            )
    };
    unsafe { LocalFree(descriptor.cast()) };

    server.map_err(|e| match e.raw_os_error() {
        // Only the first instance can lose the name to another process; a
        // failure on a replacement instance is a genuine IO error. This is the
        // Unix path's "a daemon answered on the socket".
        Some(code)
            if first && (code == ERROR_ACCESS_DENIED as i32 || code == ERROR_PIPE_BUSY as i32) =>
        {
            IpcError::AlreadyRunning
        }
        _ => IpcError::Io(e),
    })
}

/// Converts an SDDL string into a security descriptor the caller must LocalFree
fn security_descriptor(sddl: &[u16]) -> Result<PSECURITY_DESCRIPTOR, IpcError> {
    let mut descriptor: PSECURITY_DESCRIPTOR = std::ptr::null_mut();
    // SAFETY: `sddl` is NUL-terminated by `wide`, and the out-pointer is valid.
    let ok = unsafe {
        ConvertStringSecurityDescriptorToSecurityDescriptorW(
            sddl.as_ptr(),
            SDDL_REVISION_1,
            &mut descriptor,
            std::ptr::null_mut(),
        )
    };
    if ok == 0 {
        return Err(IpcError::Io(std::io::Error::last_os_error()));
    }
    Ok(descriptor)
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// Returns the calling process's user SID in string form (`S-1-5-21-...`)
fn current_user_sid() -> Option<String> {
    unsafe {
        let mut token: HANDLE = std::ptr::null_mut();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) == 0 {
            return None;
        }

        // First call sizes the buffer, second fills it.
        let mut len: u32 = 0;
        GetTokenInformation(token, TokenUser, std::ptr::null_mut(), 0, &mut len);
        if len == 0 {
            CloseHandle(token);
            return None;
        }
        let mut buf = vec![0u8; len as usize];
        let ok = GetTokenInformation(token, TokenUser, buf.as_mut_ptr().cast(), len, &mut len);
        CloseHandle(token);
        if ok == 0 {
            return None;
        }

        // `buf` is a Vec<u8>, so it carries no alignment guarantee for TOKEN_USER
        let user: TOKEN_USER = std::ptr::read_unaligned(buf.as_ptr() as *const TOKEN_USER);
        sid_string(user.User.Sid)
    }
}

/// A SID in string form (`S-1-5-21-...`).
///
/// # Safety
/// `sid` must be null or point to a valid SID.
unsafe fn sid_string(sid: PSID) -> Option<String> {
    if sid.is_null() {
        return None;
    }
    let mut sid_str: *mut u16 = std::ptr::null_mut();
    if ConvertSidToStringSidW(sid, &mut sid_str) == 0 {
        return None;
    }
    let chars = (0..).take_while(|&i| *sid_str.add(i) != 0).count();
    let text = String::from_utf16_lossy(std::slice::from_raw_parts(sid_str, chars));
    LocalFree(sid_str.cast());
    Some(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    const USER: &str = "S-1-5-21-1004336348-1177238915-682003330-1001";

    #[test]
    fn a_pipe_another_account_created_is_not_this_users_daemon() {
        assert!(owner_may_serve(USER, USER));
        assert!(!owner_may_serve(
            "S-1-5-21-1004336348-1177238915-682003330-1002",
            USER
        ));
        // Everyone, Authenticated Users, Users
        for other in ["S-1-1-0", "S-1-5-11", "S-1-5-32-545"] {
            assert!(!owner_may_serve(other, USER), "{other}");
        }
    }

    #[test]
    fn a_pipe_owned_by_system_or_administrators_is_accepted() {
        assert!(owner_may_serve("S-1-5-18", USER));
        assert!(owner_may_serve("S-1-5-32-544", USER));
    }

    #[test]
    fn a_pipe_this_process_created_is_owned_by_this_user() {
        let addr = PathBuf::from(format!(r"\\.\pipe\opad-test-{}-owner", std::process::id()));
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        rt.block_on(async {
            let listener = create_listener(&addr).expect("create_listener");
            // A second claim of the name finds this user's pipe: a daemon
            // already running, not a stranger
            assert!(matches!(
                create_listener(&addr),
                Err(IpcError::AlreadyRunning)
            ));
            // That second claim opened and closed the waiting instance, so
            // the first connection accepted is that probe, already gone. The
            // listener has to outlive it: the name goes with its last instance
            let accept = tokio::spawn(async move {
                let mut served = Vec::new();
                loop {
                    if let Ok(stream) = listener.accept().await {
                        served.push(stream);
                    }
                }
            });
            connect(&addr)
                .await
                .expect("this user's own pipe is accepted");
            accept.abort();
        });
    }
}
