use parking_lot::Mutex;
use std::sync::Arc;
use std::time::Duration;
use tracing::{info, warn};

use opad_ipc::{
    read_request, send_response, IpcRequest, IpcResponse, IpcTransport, Watch,
    IPC_PROTOCOL_VERSION, MAX_WATCHES, MIN_WATCH_INTERVAL_MS,
};
use opad_storage::Storage;

use super::handle_ipc_request;
use crate::log_hub::LogHub;
use crate::runtime::{DaemonState, FlashHolder, PendingOperations};
use crate::sync::DeviceLink;
use crate::updater::UpdateService;

/// `Handshake`: a client of another IPC protocol or another version is
/// turned away here
pub(super) fn handshake(
    client_protocol: u32,
    client_version: String,
    state: &Arc<Mutex<DaemonState>>,
) -> IpcResponse {
    if client_protocol != IPC_PROTOCOL_VERSION {
        return IpcResponse::HandshakeRejected {
            daemon_protocol: IPC_PROTOCOL_VERSION,
            reason: format!(
                "IPC protocol version mismatch: client is {}, daemon is {}",
                client_protocol, IPC_PROTOCOL_VERSION
            ),
            daemon_version: Some(env!("CARGO_PKG_VERSION").to_string()),
        };
    }
    // §U-2: after an in-place app update the files on disk are new
    // while this process is still the old binary. A new GUI talking to
    // an old daemon must fail loudly, not misbehave subtly — the two
    // always ship together, so differing versions mean exactly this.
    let daemon_version = env!("CARGO_PKG_VERSION");
    if client_version != daemon_version {
        // `reason` keeps its wording: an app of the previous release
        // finds the versions in it (tests/ipc_tests.rs pins it). Remove that
        // promise one release after `daemon_version` shipped.
        return IpcResponse::HandshakeRejected {
            daemon_protocol: IPC_PROTOCOL_VERSION,
            daemon_version: Some(daemon_version.to_string()),
            reason: format!(
                "Version mismatch: this client is {} but the running daemon is {}. \
                 The app was updated; restart opad-daemon to finish.",
                client_version, daemon_version
            ),
        };
    }
    let st = state.lock();
    IpcResponse::HandshakeAck {
        daemon_version: env!("CARGO_PKG_VERSION").to_string(),
        daemon_protocol: IPC_PROTOCOL_VERSION,
        device_connected: st.device_connected,
    }
}

/// `Shutdown`
pub(super) fn shutdown(state: &Arc<Mutex<DaemonState>>) -> IpcResponse {
    if state.lock().flash.is_some() {
        return IpcResponse::OperationRejected {
            reason: "The pad is being flashed; the daemon stops once that is done".to_string(),
        };
    }
    info!("Asked to exit over IPC");
    crate::shutdown::request();
    IpcResponse::ShuttingDown
}

/// What a request does to a flash pause the connection holds
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FlashStep {
    Prepare,
    Release,
    Other,
}

impl FlashStep {
    pub fn of(req: &IpcRequest) -> Self {
        match req {
            IpcRequest::PrepareFlash => FlashStep::Prepare,
            IpcRequest::FinishFlash | IpcRequest::ResumeDevice => FlashStep::Release,
            _ => FlashStep::Other,
        }
    }
}

/// Whether a connection holds the pad paused for a flash after this request.
/// The daemon resumes the pad itself when such a connection drops (a killed
/// or crashed `opadctl flash`), so the pad cannot stay paused until restart.
pub fn holds_flash_pause(held: bool, step: FlashStep, resp: &IpcResponse) -> bool {
    match step {
        FlashStep::Prepare => held || matches!(resp, IpcResponse::ReadyForFlash { .. }),
        FlashStep::Release => false,
        FlashStep::Other => held,
    }
}

/// Clears a client's flash pause its connection left behind. False when the
/// pause is no longer a client's, so there is nothing of it to resume.
fn release_abandoned_client_flash(state: &Arc<Mutex<DaemonState>>) -> bool {
    let mut st = state.lock();
    if st.flash == Some(FlashHolder::Client) {
        st.flash = None;
        true
    } else {
        false
    }
}

/// The answer to anything but a Handshake on a connection that has not
/// completed one. The handshake is where a mismatched client (another IPC
/// protocol, or a GUI newer than the running daemon after an update) is
/// turned away; without this gate it could skip it, or ignore the rejection,
/// and still pause the pad or rewrite config.
pub fn refuse_before_handshake(handshaken: bool, req: &IpcRequest) -> Option<IpcResponse> {
    // Shutdown too: the app stops a daemon of another version with it, and
    // that daemon would refuse its handshake (D5-04)
    let allowed = matches!(req, IpcRequest::Handshake { .. } | IpcRequest::Shutdown);
    (!handshaken && !allowed).then(|| {
        IpcResponse::Error(
            "Handshake required: complete a successful Handshake before any other request"
                .to_string(),
        )
    })
}

/// One request a subscribed connection is sent the answers to
/// (`IpcRequest::Subscribe`)
struct ActiveWatch {
    request: IpcRequest,
    every: Duration,
    due: tokio::time::Instant,
    /// The answer last sent, as JSON. `None` until the first one went out.
    sent: Option<Vec<u8>>,
}

/// The watches a `Subscribe` asks for, or why it is refused
fn accept_watches(asked: Vec<Watch>) -> Result<Vec<ActiveWatch>, String> {
    if asked.len() > MAX_WATCHES {
        return Err(format!(
            "A subscription takes at most {MAX_WATCHES} watches, not {}",
            asked.len()
        ));
    }
    if asked.iter().any(|w| !w.request.can_be_watched()) {
        return Err("Only requests that read can be watched".to_string());
    }
    // All due at once: the client gets every answer as it subscribes
    let now = tokio::time::Instant::now();
    Ok(asked
        .into_iter()
        .map(|w| ActiveWatch {
            request: w.request,
            every: Duration::from_millis(w.every_ms.max(MIN_WATCH_INTERVAL_MS).into()),
            due: now,
            sent: None,
        })
        .collect())
}

impl ActiveWatch {
    /// The answer to send, or `None` when the client already has it.
    ///
    /// The log moves on rather than changing: each answer carries the entries
    /// after the last one sent, and an answer with none is only sent first.
    /// The cursor follows the last entry sent, never `latest_seq`, which would
    /// skip the rest of an answer cut at its limit.
    fn unsent(&mut self, resp: IpcResponse) -> Option<IpcResponse> {
        if let (
            IpcRequest::GetLogEntries { since_seq, .. },
            IpcResponse::LogEntries {
                entries,
                latest_seq,
            },
        ) = (&mut self.request, &resp)
        {
            match entries.last() {
                Some(last) => *since_seq = Some(last.seq),
                None if *latest_seq > 0 => *since_seq = Some(*latest_seq),
                None => {}
            }
            let first = self.sent.replace(Vec::new()).is_none();
            return (first || !entries.is_empty()).then_some(resp);
        }
        let json = serde_json::to_vec(&resp).ok()?;
        if self.sent.as_ref() == Some(&json) {
            return None;
        }
        self.sent = Some(json);
        Some(resp)
    }
}

/// Serves one IPC connection until the client leaves.
///
/// Nothing but a Handshake is served until one succeeds; a request before
/// that is refused and a rejected Handshake is answered, and in both cases
/// the connection is then closed. A pad paused for a flash by this connection
/// is resumed if the client leaves without handing it back.
///
/// After a `Subscribe` the connection is sent the answers to its watches as
/// they change, and takes no request but another `Subscribe`.
pub async fn serve_connection<S: IpcTransport + ?Sized, D: DeviceLink>(
    stream: &mut S,
    state: &Arc<Mutex<DaemonState>>,
    storage: &Arc<Mutex<Option<Storage>>>,
    device: &D,
    log_hub: &LogHub,
    pending_ops: &Arc<Mutex<PendingOperations>>,
    updates: Option<&UpdateService>,
) {
    let mut handshaken = false;
    // Set while this client has the pad paused for a flash
    let mut flash_pause = false;
    // Set by the first Subscribe that was accepted
    let mut subscribed = false;
    let mut watches: Vec<ActiveWatch> = Vec::new();

    // Requests are read by a future of their own that lives as long as the
    // connection. Reading one inside the `select!` below would drop a
    // half-read frame whenever a watch came due first.
    let (mut reader, mut writer) = tokio::io::split(stream);
    let (queue, mut requests) = tokio::sync::mpsc::channel::<IpcRequest>(1);
    let read_requests = async move {
        while let Ok(req) = read_request(&mut reader).await {
            if queue.send(req).await.is_err() {
                break;
            }
        }
    };
    tokio::pin!(read_requests);
    let mut reading = true;

    'serve: loop {
        let due = watches.iter().map(|w| w.due).min();
        let req = tokio::select! {
            biased;
            // Ends when the client leaves or sends something unreadable; the
            // queue then closes, which is what ends the connection below
            _ = &mut read_requests, if reading => {
                reading = false;
                continue;
            }
            req = requests.recv() => match req {
                Some(req) => req,
                None => break,
            },
            _ = tokio::time::sleep_until(due.unwrap_or_else(tokio::time::Instant::now)),
                if due.is_some() =>
            {
                let now = tokio::time::Instant::now();
                for watch in watches.iter_mut().filter(|w| w.due <= now) {
                    watch.due = now + watch.every;
                    let resp = handle_ipc_request(
                        watch.request.clone(),
                        state,
                        storage,
                        device,
                        log_hub,
                        pending_ops,
                        updates,
                    )
                    .await;
                    if let Some(resp) = watch.unsent(resp) {
                        if send_response(&mut writer, &resp).await.is_err() {
                            break 'serve;
                        }
                    }
                }
                continue;
            }
        };

        if let Some(refused) = refuse_before_handshake(handshaken, &req) {
            warn!("IPC request before a successful handshake; closing the connection");
            let _ = send_response(&mut writer, &refused).await;
            break;
        }
        let resp = match req {
            IpcRequest::Subscribe { watches: asked } => match accept_watches(asked) {
                Ok(accepted) => {
                    watches = accepted;
                    subscribed = true;
                    IpcResponse::Subscribed
                }
                Err(reason) => IpcResponse::Error(reason),
            },
            // The client could not tell this answer from a watch's
            _ if subscribed => IpcResponse::Error(
                "This connection is subscribed and takes no other request; \
                 ask on a connection of its own"
                    .to_string(),
            ),
            req => {
                let step = FlashStep::of(&req);
                let resp =
                    handle_ipc_request(req, state, storage, device, log_hub, pending_ops, updates)
                        .await;
                flash_pause = holds_flash_pause(flash_pause, step, &resp);
                resp
            }
        };
        let rejected = matches!(resp, IpcResponse::HandshakeRejected { .. });
        handshaken |= matches!(resp, IpcResponse::HandshakeAck { .. });
        if send_response(&mut writer, &resp).await.is_err() || rejected {
            break;
        }
    }
    // Only while the pause is still that client's: once it was handed back,
    // the port may belong to the daemon's own firmware update
    if flash_pause && release_abandoned_client_flash(state) {
        warn!(
            "The client that paused the pad for a flash disconnected without resuming it; resuming device discovery"
        );
        device.resume();
    }
}
