pub mod flash;
pub mod ota;

use bytes::BytesMut;
use chrono::{Datelike, Local, Timelike};
use opad_layout::{Layout, Screen};
use opad_model::board_test::{BoardTestReport, HeAdcChannel, HeAdcReport, HeAdcSpeed, InputModule};
use opad_model::pad_contract::{self as contract, HeWireFields};
use opad_model::ui_source::SourceValue;
use opad_model::{CounterState, DeviceConfig, DeviceInfo, HeKeyConfig, SwipeAction};
pub use opad_protocol::proto;
use opad_protocol::proto::{host_to_device, DeviceToHost, HostToDevice};
use opad_protocol::{decode_device_message_framed, encode_host_message_as, Framing};
use parking_lot::Mutex;
use serialport::SerialPortType;
use std::collections::HashMap;
use std::io::{Read, Write};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};
use thiserror::Error;
use tokio::sync::{broadcast, mpsc};
use tracing::{debug, info, warn};

/// The only VID OPad firmware has used: 303a:8415 today, 303a:4001 on the
/// release candidates (firmware/main/usb/usb_descriptors.c). Discovery goes
/// by the strings, not the PID, so both connect.
pub const ESPRESSIF_VID: u16 = opad_model::pad_contract::usb::VID;
pub use opad_model::{canonical_device_id, DEVICE_ID_PREFIX};
/// USB PID of the ESP32-S3 ROM download bootloader (USB-Serial-JTAG)
pub const ESP_ROM_BOOTLOADER_PID: u16 = opad_model::pad_contract::usb::ROM_BOOTLOADER_PID;

#[derive(Debug, Error)]
pub enum DeviceError {
    #[error("Serial port error: {0}")]
    Serial(#[from] serialport::Error),
    #[error("Protocol error: {0}")]
    Protocol(#[from] opad_protocol::ProtocolError),
    #[error("IO error: {0}")]
    Io(#[from] std::io::Error),
    #[error("Device not connected")]
    NotConnected,
    #[error("Device command queue busy")]
    Busy,
}

#[derive(Debug, Clone)]
pub enum DeviceEvent {
    /// Which host install the pad says owns it (§W3-2).
    ///
    /// Emitted from the HelloAck arm *before* `Counters` and `Connected`, and
    /// emitted on every HelloAck even when the pad reports nothing, so a pad
    /// that sends no owner can never be judged against the previous pad's.
    /// That is the R3 failure mode exactly, and it is what §W3-3 warns about.
    Ownership {
        owner_id: Vec<u8>,
    },
    Connected(DeviceInfo, Option<DeviceConfig>),
    Disconnected,
    StatusUpdate(proto::DeviceStatus),
    Counters(CounterState),
    CounterSyncResult {
        seq: u32,
        success: bool,
        message: String,
        state: Option<CounterState>,
    },
    ConfigAck {
        seq: u32,
        success: bool,
        message: String,
        current_config: Option<DeviceConfig>,
    },
    LogBatch(proto::LogEventBatch),
    LayoutAck {
        screen: u8,
        success: bool,
        message: String,
    },
    PinDetected {
        key_id: u32,
        gpio: u32,
        success: bool,
    },
    /// The pad's answer to `run_board_test`
    BoardTest(BoardTestReport),
    /// Whether the connecting pad sends `KeyPresses` (issue #2). From the
    /// same HelloAck as `Connected`, and sent before it.
    KeyPressTimes(bool),
    /// Key-downs timed on the pad, oldest first: (key 1 or 2, pad µs)
    KeyPresses {
        /// The pad's clock when it built the batch
        now_us: u64,
        presses: Vec<(u8, u64)>,
        /// Presses the pad lost to a full buffer since the last batch
        dropped: u32,
        /// When this host received the batch
        received: Instant,
    },
    /// Live progress event during Hall Effect calibration
    HeCalibrationProgress(proto::HeCalibrationProgress),
    /// The pad's answer to each step of a firmware update over USB
    OtaStatus(proto::OtaStatus),
    /// Whether a ClaimOwnership stuck (F5-08). Only from firmware whose
    /// HelloAck said `claim_ownership_ack`; older firmware never answers.
    ClaimOwnershipAck {
        seq: u32,
        success: bool,
        message: String,
    },
}

/// How often the worker looks for a pad while none is connected (§W1-2).
///
/// Windows has no udev, and `RegisterDeviceNotification` needs an HWND and a
/// message pump — machinery a headless daemon has no other use for, and a
/// Windows-only failure surface next to the serial port. §W1-2 explicitly
/// allows the reconnect poll instead, so this is that poll, fast enough that
/// the "connects within 2 s" acceptance holds on both platforms with margin.
/// Enumeration is a `/sys` read on Linux and a SetupAPI class query on Windows;
/// neither is expensive at this rate, and neither writes storage, so P1-3 is
/// unaffected however often it runs.
const PORT_SCAN_INTERVAL: Duration = Duration::from_millis(400);

/// Backoff after a port exists but will not open. Usually another process is
/// holding it — on Windows serial handles are exclusive — and retrying fast
/// helps nobody.
const PORT_OPEN_RETRY_INTERVAL: Duration = Duration::from_millis(1500);

/// Settle time after a disconnect, before looking again. Long enough for the
/// device node to go away on unplug, short enough that a replug reconnects
/// inside the same acceptance window.
const RECONNECT_SETTLE_INTERVAL: Duration = Duration::from_millis(300);

/// The pad queues each frame whole (usb_cdc_write), so bytes that stay an
/// incomplete frame this long are a false start or a torn stream: drop them
/// and re-handshake rather than wait for a length that will never arrive.
/// Device events buffered per subscriber before the slowest one lags
pub const EVENT_BUFFER: usize = 256;

/// Read timeout of the worker's port. The worker alternates between sending
/// queued commands and a blocking read, so this bounds how long a command (the
/// HUD's telemetry) waits behind a quiet line.
const WORKER_READ_TIMEOUT: Duration = Duration::from_millis(10);

const STALE_PARTIAL_FRAME: Duration = Duration::from_millis(500);

/// Hello retry interval until the pad answers. Each retry switches framing:
/// the marked one first, then the legacy one firmware before the AA 55 marker
/// parses, so a pad of either age is found within one or two retries.
const HELLO_RETRY: Duration = Duration::from_millis(400);
/// How long one message may take to go out. The port's timeout is the short
/// read poll, and the pad stops reading USB for longer than that while it
/// builds a screen, so a write retries until this deadline instead of giving
/// up mid-frame and leaving half a message on the wire.
const WRITE_DEADLINE: Duration = Duration::from_millis(1000);

/// Hellos in a row without an answer before the port is closed and reopened.
/// Closing drops DTR, which resets the pad's frame parser whatever state a
/// half-read frame left it in.
const HELLOS_BEFORE_REOPEN: u32 = 10;

/// What the worker does when a Hello is due
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum HelloDue {
    /// Send another one
    Send,
    /// Close and reopen the port to drop DTR, but keep reporting the pad as
    /// connected: an established pad whose parser desynced gets one reopen to
    /// recover before anyone upstream is told it is gone
    ReopenHeld,
    /// Close the port. Upstream hears `Disconnected` if it was connected.
    Drop,
}

/// `held`: this port was reopened by [`HelloDue::ReopenHeld`] and has not
/// answered since
fn hello_due(unanswered: u32, connected: bool, held: bool) -> HelloDue {
    if unanswered < HELLOS_BEFORE_REOPEN {
        HelloDue::Send
    } else if connected && !held {
        HelloDue::ReopenHeld
    } else {
        HelloDue::Drop
    }
}

/// Whether a decoded frame other than a HelloAck reaches the event stream.
/// Only a port that has not been handshaken with drops frames: once the pad is
/// connected, a re-Hello re-confirms framing but a CounterSyncResp or
/// LayoutAck already in flight is still delivered. A port reopened to recover
/// (framing unknown again) waits for the HelloAck like a new one.
fn accept_frame(has_hello_ack: bool, connected: bool, framing_known: bool) -> bool {
    has_hello_ack || (connected && framing_known)
}

/// Which framing the n-th unanswered Hello uses
fn hello_framing(attempt: u32) -> Framing {
    if attempt.is_multiple_of(2) {
        Framing::Marked
    } else {
        Framing::Legacy
    }
}

/// What [`Handshake::step`] asks its caller to do
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum HelloStep {
    /// No Hello is due: keep reading
    Wait,
    /// Write a Hello in this framing now (already counted as sent)
    Send(Framing),
    /// See [`HelloDue::ReopenHeld`]
    ReopenHeld,
    /// See [`HelloDue::Drop`]
    Drop,
}

/// The dual-framing Hello handshake (§6.1), the one copy of it that both the
/// worker and the tier-2 probe drive.
///
/// It owns only the decisions: when a Hello is due, in which framing, and what
/// a HelloAck changes. The caller owns the port and keeps servicing frames
/// between Hellos (the worker delivers them across a re-Hello, O9).
///
/// Timing: a Hello every [`HELLO_RETRY`] (400 ms) until one is answered,
/// alternating marked / legacy via [`hello_framing`] while the pad's framing
/// is unknown and repeating the known framing once it is. After
/// [`HELLOS_BEFORE_REOPEN`] unanswered Hellos [`hello_due`] decides between a
/// held reopen and a drop, whatever the framing.
#[derive(Debug, Default)]
struct Handshake {
    /// None = a Hello is due now. Never a backdated Instant: on Windows
    /// `Instant::now() - d` panics during the first `d` after boot.
    last_hello: Option<Instant>,
    /// The last Hello was answered with an OPAD HelloAck
    answered: bool,
    /// The pad's framing, from its first HelloAck; frames go out in it and
    /// only it is parsed. Unknown until the first answer.
    framing: Option<Framing>,
    /// Hellos sent since the last answer
    unanswered: u32,
    /// The pad's HelloAck said `frame_crc`: commands go out as checked frames
    crc: bool,
}

impl Handshake {
    /// Whether the retry timer has run out (or was never started)
    fn retry_due(&self, now: Instant) -> bool {
        !self.answered
            && self
                .last_hello
                .is_none_or(|t| now.saturating_duration_since(t) >= HELLO_RETRY)
    }

    /// The next thing to do at `now`. A `Send` is recorded as sent, so the
    /// caller must write it (a failed write is retried on the next cadence).
    fn step(&mut self, now: Instant, connected: bool, held: bool) -> HelloStep {
        if !self.retry_due(now) {
            return HelloStep::Wait;
        }
        match hello_due(self.unanswered, connected, held) {
            HelloDue::Send => {}
            HelloDue::ReopenHeld => return HelloStep::ReopenHeld,
            HelloDue::Drop => return HelloStep::Drop,
        }
        self.last_hello = Some(now);
        let framing = self.framing.unwrap_or(hello_framing(self.unanswered));
        self.unanswered += 1;
        HelloStep::Send(framing)
    }

    /// Ask again now: a rehandshake request, or a torn stream was dropped.
    /// The framing stays known and the unanswered count keeps running.
    fn restart(&mut self) {
        self.answered = false;
        self.last_hello = None;
    }

    /// Records an OPAD HelloAck that arrived in `framing`. Returns true when
    /// this answer is what taught the pad's framing.
    fn answered_in(&mut self, framing: Framing) -> bool {
        self.answered = true;
        self.unanswered = 0;
        let learned = self.framing.is_none();
        if learned {
            // A checked frame is the marked framing with a CRC
            self.framing = Some(match framing {
                Framing::Checked => Framing::Marked,
                other => other,
            });
        }
        learned
    }

    /// The framing commands are written in: checked once the pad agreed to
    /// it on the marked framing, else the pad's framing
    fn send_framing(&self) -> Option<Framing> {
        match self.framing {
            Some(Framing::Marked) if self.crc => Some(Framing::Checked),
            other => other,
        }
    }

    /// See [`accept_frame`]
    fn accepts_frames(&self, connected: bool) -> bool {
        accept_frame(self.answered, connected, self.framing.is_some())
    }
}

/// Hellos a tier-2 probe sends before giving up: one per framing, each given a
/// full [`HELLO_RETRY`] to be answered. The probe ends when the handshake
/// would send the next one, so its window is `PROBE_HELLOS * HELLO_RETRY`
/// (800 ms, plus up to one [`WORKER_READ_TIMEOUT`] per Hello of read slack).
const PROBE_HELLOS: u32 = 2;

/// Whether a probe whose handshake has sent `hellos` unanswered Hellos and has
/// one due again should give up rather than send it
fn probe_exhausted(hellos: u32) -> bool {
    hellos >= PROBE_HELLOS
}

/// A port with an OPad VID but no identifying strings is probed again this
/// often (the pad may have been booting). Other unknown ports are probed once
/// per appearance: opening a stranger's port can reset it (Arduino-style boards).
const PROBE_RETRY_KNOWN_VID: Duration = Duration::from_secs(5);

pub struct DeviceManager {
    cmd_tx: mpsc::Sender<HostToDevice>,
    event_tx: broadcast::Sender<DeviceEvent>,
    is_connected: Arc<AtomicBool>,
    is_paused: Arc<AtomicBool>,
    is_port_open: Arc<AtomicBool>,
    seq_counter: Arc<AtomicU32>,
    /// Port of the pad last handshaken with, for flashing without re-discovery
    last_port: Arc<Mutex<Option<String>>>,
    /// Asks the worker to re-send Hello, so the pad re-announces its state
    rehello: Arc<AtomicBool>,
    /// Set when a message to the pad could not be written; see
    /// [`DeviceManager::take_lost_writes`]
    lost_writes: Arc<AtomicBool>,
    /// The connected pad answers `run_board_test` (HelloAck.board_test)
    board_test: Arc<AtomicBool>,
    /// Highest built-in animation the connected pad plays
    /// (HelloAck.builtin_animations); 0 = none
    builtin_animations: Arc<AtomicU32>,
    /// The connected pad restarts when asked (HelloAck.restart)
    restart: Arc<AtomicBool>,
    /// The connected pad shows tap rates per second when a widget asks
    /// (HelloAck.tap_rate_per_second)
    tap_rate_per_second: Arc<AtomicBool>,
    /// The connected pad supports Hall Effect calibration (HelloAck.he_calibration)
    he_calibration: Arc<AtomicBool>,
    /// Largest firmware piece the connected pad takes over this connection
    /// (HelloAck.ota_chunk_max); 0 = it is flashed through the ROM bootloader
    ota_chunk_max: Arc<AtomicU32>,
    /// Live key view: whether the pad streams it, the newest sample, and when
    /// the stream was last asked to keep going
    he_live: Arc<HeLiveState>,
}

/// How long a live sample counts as current. The pad sends one every 20 ms,
/// so an older one means it stopped (a map started, or it went away).
const HE_LIVE_FRESH: Duration = Duration::from_millis(300);
/// The pad keeps streaming for 2 s after each request
/// (HostToDevice.he_live_view); asking every second keeps it going.
const HE_LIVE_KEEPALIVE: Duration = Duration::from_secs(1);

#[derive(Default)]
struct HeLiveState {
    supported: AtomicBool,
    latest: Mutex<Option<(opad_model::HeLiveSample, Instant)>>,
    requested_at: Mutex<Option<Instant>>,
}

impl DeviceManager {
    pub fn new_dummy() -> (Self, broadcast::Receiver<DeviceEvent>) {
        let (cmd_tx, mut cmd_rx) = mpsc::channel::<HostToDevice>(64);
        let (event_tx, event_rx) = broadcast::channel(EVENT_BUFFER);
        let is_connected = Arc::new(AtomicBool::new(false));
        let is_paused = Arc::new(AtomicBool::new(false));
        let is_port_open = Arc::new(AtomicBool::new(false));
        let seq_counter = Arc::new(AtomicU32::new(1));
        let last_port = Arc::new(Mutex::new(None));
        let rehello = Arc::new(AtomicBool::new(false));
        let lost_writes = Arc::new(AtomicBool::new(false));
        let board_test = Arc::new(AtomicBool::new(false));
        let builtin_animations = Arc::new(AtomicU32::new(0));
        let restart = Arc::new(AtomicBool::new(false));
        let tap_rate_per_second = Arc::new(AtomicBool::new(false));
        let he_calibration = Arc::new(AtomicBool::new(false));
        let he_live = Arc::new(HeLiveState::default());
        tokio::spawn(async move { while cmd_rx.recv().await.is_some() {} });
        (
            Self {
                cmd_tx,
                event_tx,
                is_connected,
                is_paused,
                is_port_open,
                seq_counter,
                last_port,
                rehello,
                lost_writes,
                board_test,
                builtin_animations,
                restart,
                tap_rate_per_second,
                he_calibration,
                ota_chunk_max: Arc::new(AtomicU32::new(0)),
                he_live,
            },
            event_rx,
        )
    }

    pub fn new() -> (Self, broadcast::Receiver<DeviceEvent>) {
        let (cmd_tx, mut cmd_rx) = mpsc::channel::<HostToDevice>(64);
        let (event_tx, event_rx) = broadcast::channel(EVENT_BUFFER);
        let is_connected = Arc::new(AtomicBool::new(false));
        let is_paused = Arc::new(AtomicBool::new(false));
        let seq_counter = Arc::new(AtomicU32::new(1));

        let is_conn_clone = is_connected.clone();
        let is_paused_clone = is_paused.clone();
        let is_port_open = Arc::new(AtomicBool::new(false));
        let is_open_clone = is_port_open.clone();
        let event_tx_clone = event_tx.clone();
        let last_port = Arc::new(Mutex::new(None));
        let last_port_clone = last_port.clone();
        let rehello = Arc::new(AtomicBool::new(false));
        let rehello_clone = rehello.clone();
        let lost_writes = Arc::new(AtomicBool::new(false));
        let lost_writes_clone = lost_writes.clone();
        let board_test = Arc::new(AtomicBool::new(false));
        let board_test_clone = board_test.clone();
        let builtin_animations = Arc::new(AtomicU32::new(0));
        let builtin_animations_clone = builtin_animations.clone();
        let restart = Arc::new(AtomicBool::new(false));
        let restart_clone = restart.clone();
        let tap_rate_per_second = Arc::new(AtomicBool::new(false));
        let tap_rate_per_second_clone = tap_rate_per_second.clone();
        let he_calibration = Arc::new(AtomicBool::new(false));
        let he_calibration_clone = he_calibration.clone();
        let ota_chunk_max = Arc::new(AtomicU32::new(0));
        let ota_chunk_max_clone = ota_chunk_max.clone();
        let he_live = Arc::new(HeLiveState::default());
        let he_live_clone = he_live.clone();

        // The worker managing the serial port lifecycle, on a named thread of
        // its own rather than one of tokio's blocking-pool threads it would
        // hold forever. A panic in it is caught: the pad is reported gone and
        // the worker starts over, instead of a frozen pad nobody notices.
        let supervisor_conn = is_connected.clone();
        let supervisor_open = is_port_open.clone();
        let supervisor_events = event_tx.clone();
        let mut worker = move || {
            let mut read_buf = BytesMut::with_capacity(8192);
            // Last open failure, so a port that keeps refusing is reported once
            // rather than on every retry. Cleared when the pad goes away.
            let mut last_open_error: Option<String> = None;
            let mut probes = ProbeHistory::default();
            // Set while a connected pad's port is being reopened to recover
            // (HelloDue::ReopenHeld): still reported as connected, and dropped
            // for real if the reopen fails or goes unanswered too
            let mut held = false;
            // The held pad could not even be reopened: it is gone
            let drop_held = |held: &mut bool, cmd_rx: &mut mpsc::Receiver<HostToDevice>| {
                if std::mem::take(held) && is_conn_clone.swap(false, Ordering::SeqCst) {
                    while cmd_rx.try_recv().is_ok() {}
                    let _ = event_tx_clone.send(DeviceEvent::Disconnected);
                }
            };

            loop {
                if is_paused_clone.load(Ordering::SeqCst) {
                    // The worker alone reports the disconnect, so it cannot
                    // race a HelloAck being processed (D1-05)
                    held = false;
                    if is_conn_clone.swap(false, Ordering::SeqCst) {
                        while cmd_rx.try_recv().is_ok() {}
                        let _ = event_tx_clone.send(DeviceEvent::Disconnected);
                    }
                    std::thread::sleep(Duration::from_millis(200));
                    continue;
                }

                // Busy with ports from here (probing or opening), so a pause
                // that waits for the port to be free waits for this too; the
                // pause is checked again after claiming it (D1-05)
                is_open_clone.store(true, Ordering::SeqCst);
                if is_paused_clone.load(Ordering::SeqCst) {
                    is_open_clone.store(false, Ordering::SeqCst);
                    continue;
                }

                // Discover target serial port
                let port_path = match discover_port(&mut probes) {
                    Some(p) => p,
                    None => {
                        is_open_clone.store(false, Ordering::SeqCst);
                        debug!("Searching for OPad ESP32-S3 USB port...");
                        drop_held(&mut held, &mut cmd_rx);
                        last_open_error = None;
                        std::thread::sleep(PORT_SCAN_INTERVAL);
                        continue;
                    }
                };

                if last_open_error.is_none() {
                    info!("Opening OPad serial port at {}", port_path);
                }
                let port_builder = serialport::new(&port_path, 115200).timeout(WORKER_READ_TIMEOUT);

                let mut port = match port_builder.open() {
                    Ok(mut p) => {
                        let _ = p.write_data_terminal_ready(true);
                        let _ = p.write_request_to_send(true);
                        last_open_error = None;
                        p
                    }
                    Err(e) => {
                        is_open_clone.store(false, Ordering::SeqCst);
                        let message = e.to_string();
                        if last_open_error.as_deref() != Some(message.as_str()) {
                            warn!(
                                "Cannot open OPad serial port {}: {}{} (retrying every {:?})",
                                port_path,
                                message,
                                open_error_hint(&e),
                                PORT_OPEN_RETRY_INTERVAL
                            );
                            last_open_error = Some(message);
                        } else {
                            debug!("Failed to open port {}: {}", port_path, e);
                        }
                        drop_held(&mut held, &mut cmd_rx);
                        std::thread::sleep(PORT_OPEN_RETRY_INTERVAL);
                        continue;
                    }
                };

                // Connected only once the pad answers Hello with its identity:
                // an open port proves nothing about what is on the other end
                is_open_clone.store(true, Ordering::SeqCst);
                debug!("Opened {}; waiting for HelloAck", port_path);

                let mut raw_buf = [0u8; 1024];
                let mut handshake = Handshake::default();
                let mut partial_since: Option<Instant> = None;
                // Set when the loop below leaves to reopen a held connection
                let mut reopen_held = false;

                // Inner communication loop
                loop {
                    if is_paused_clone.load(Ordering::SeqCst) {
                        info!("Pause requested; releasing serial port on {}", port_path);
                        break;
                    }

                    if partial_since.is_some_and(|t| t.elapsed() >= STALE_PARTIAL_FRAME) {
                        warn!(
                            "Dropping {} bytes of an incomplete frame; re-sending Hello",
                            read_buf.len()
                        );
                        read_buf.clear();
                        partial_since = None;
                        handshake.restart();
                    }

                    if rehello_clone.swap(false, Ordering::SeqCst) {
                        handshake.restart();
                    }

                    // A frame that did not all go out this pass
                    let mut write_failure: Option<WriteFailed> = None;

                    // Periodic Hello retry until HelloAck is received (§6.1)
                    let connected = is_conn_clone.load(Ordering::SeqCst);
                    match handshake.step(Instant::now(), connected, held) {
                        HelloStep::Wait => {}
                        HelloStep::Send(hello_as) => {
                            if let Err(e) = write_hello(&mut port, hello_as) {
                                debug!("Failed to write Hello: {}", e);
                                write_failure = Some(e);
                            }
                        }
                        HelloStep::ReopenHeld => {
                            warn!(
                                "The pad on {} stopped answering Hello; reopening the port to reset it",
                                port_path
                            );
                            reopen_held = true;
                            break;
                        }
                        HelloStep::Drop => {
                            if connected {
                                warn!(
                                    "The pad on {} still does not answer Hello; treating it as disconnected",
                                    port_path
                                );
                            } else {
                                debug!("No answer to Hello on {}; reopening it", port_path);
                            }
                            break;
                        }
                    }
                    let framing = handshake.framing;

                    // 1. Drain incoming command queue to transmit to device.
                    // Held until the framing is known: commands queue here only
                    // while a held connection is being reopened, and belong to
                    // the pad once it answers in its own framing. Also held
                    // this pass after a Hello failed to go out.
                    while let Some(cmd) = framing
                        .filter(|_| write_failure.is_none())
                        .and_then(|_| cmd_rx.try_recv().ok())
                    {
                        let as_framing = handshake.send_framing().unwrap_or(Framing::Marked);
                        let encoded = match encode_host_message_as(&cmd, as_framing) {
                            Ok(encoded) => encoded,
                            Err(e) => {
                                // Never reaches the pad: said, and counted as
                                // a lost write so the owner resends its state
                                warn!("A message for the pad could not be encoded: {}", e);
                                lost_writes_clone.store(true, Ordering::SeqCst);
                                continue;
                            }
                        };
                        if let Err(e) = write_frame(&mut *port, &encoded, WRITE_DEADLINE) {
                            warn!("Failed to write to device: {}", e);
                            // Whatever it carried is gone: the owner
                            // resends its state rather than leave the pad
                            // without it
                            lost_writes_clone.store(true, Ordering::SeqCst);
                            write_failure = Some(e);
                            break;
                        }
                    }
                    if let Some(e) = write_failure.take() {
                        match after_write_failure(e.partial, connected, held) {
                            WriteRecovery::Keep => {}
                            WriteRecovery::ReopenHeld => {
                                warn!(
                                    "A frame to {} was cut short; reopening the port to reset the pad's reader",
                                    port_path
                                );
                                reopen_held = true;
                                break;
                            }
                            WriteRecovery::Reopen => {
                                debug!("A frame to {} was cut short; reopening it", port_path);
                                break;
                            }
                        }
                    }

                    // 2. Read incoming serial bytes
                    match port.read(&mut raw_buf) {
                        Ok(n) if n > 0 => {
                            let len_before = read_buf.len();
                            read_buf.extend_from_slice(&raw_buf[..n]);

                            // Parse all ready frames; a bad one is skipped, not fatal
                            loop {
                                match decode_device_message_framed(&mut read_buf, handshake.framing)
                                {
                                    Ok(Some((msg, msg_framing))) => {
                                        if let Some(proto::device_to_host::Payload::HelloAck(ack)) =
                                            &msg.payload
                                        {
                                            if !is_opad_device_id(&ack.device_id) {
                                                warn!(
                                                    "{} answered Hello as {:?}, not an OPad; ignoring it",
                                                    port_path, ack.device_id
                                                );
                                                continue;
                                            }
                                            held = false;
                                            board_test_clone
                                                .store(ack.board_test, Ordering::SeqCst);
                                            builtin_animations_clone
                                                .store(ack.builtin_animations, Ordering::SeqCst);
                                            restart_clone.store(ack.restart, Ordering::SeqCst);
                                            tap_rate_per_second_clone
                                                .store(ack.tap_rate_per_second, Ordering::SeqCst);
                                            he_calibration_clone
                                                .store(ack.he_calibration, Ordering::SeqCst);
                                            ota_chunk_max_clone
                                                .store(ack.ota_chunk_max, Ordering::SeqCst);
                                            he_live_clone
                                                .supported
                                                .store(ack.he_live, Ordering::SeqCst);
                                            // Checked frames from here on if the pad
                                            // said so; firmware predating it never does
                                            let crc =
                                                ack.frame_crc && msg_framing != Framing::Legacy;
                                            if crc && !handshake.crc {
                                                info!("{} uses checked frames (CRC-16)", port_path);
                                            }
                                            handshake.crc = crc;
                                            if handshake.answered_in(msg_framing) {
                                                debug!(
                                                    "{} speaks {:?} framing",
                                                    port_path, msg_framing
                                                );
                                            }
                                            if !is_conn_clone.swap(true, Ordering::SeqCst) {
                                                info!(
                                                    "Connected to OPad {} on {}",
                                                    ack.device_id, port_path
                                                );
                                                *last_port_clone.lock() = Some(port_path.clone());
                                            }
                                        } else if !handshake
                                            .accepts_frames(is_conn_clone.load(Ordering::SeqCst))
                                        {
                                            // Nothing is trusted before the handshake
                                            continue;
                                        }
                                        // ~50 a second while the live view is open:
                                        // kept here for polling, not broadcast
                                        if let Some(proto::device_to_host::Payload::HeLiveSample(
                                            live,
                                        )) = &msg.payload
                                        {
                                            *he_live_clone.latest.lock() =
                                                Some((he_live_sample_from(live), Instant::now()));
                                            continue;
                                        }
                                        handle_device_message(&msg, &event_tx_clone);
                                    }
                                    Ok(None) => break,
                                    Err(e) => debug!("Skipping undecodable frame: {}", e),
                                }
                            }
                            partial_since = track_partial(
                                partial_since,
                                len_before,
                                n,
                                read_buf.len(),
                                Instant::now(),
                            );
                        }
                        Ok(_) => {}
                        Err(ref e) if e.kind() == std::io::ErrorKind::TimedOut => {}
                        Err(e) => {
                            info!("Device disconnected from {}: {}", port_path, e);
                            break;
                        }
                    }
                    // No sleep: the read timeout paces an idle loop, and a busy
                    // line is drained without added delay
                }

                drop(port);
                is_open_clone.store(false, Ordering::SeqCst);
                read_buf.clear();
                if reopen_held {
                    // Still connected as far as anyone upstream knows; queued
                    // commands wait for the pad's answer on the reopened port
                    held = true;
                    std::thread::sleep(RECONNECT_SETTLE_INTERVAL);
                    continue;
                }
                held = false;
                let was_connected = is_conn_clone.swap(false, Ordering::SeqCst);
                board_test_clone.store(false, Ordering::SeqCst);
                builtin_animations_clone.store(0, Ordering::SeqCst);
                restart_clone.store(false, Ordering::SeqCst);
                tap_rate_per_second_clone.store(false, Ordering::SeqCst);
                he_calibration_clone.store(false, Ordering::SeqCst);
                ota_chunk_max_clone.store(0, Ordering::SeqCst);
                he_live_clone.supported.store(false, Ordering::SeqCst);
                *he_live_clone.latest.lock() = None;
                *he_live_clone.requested_at.lock() = None;

                // Drain any pending commands on disconnect so they are never replayed to a new connection
                while cmd_rx.try_recv().is_ok() {}
                // A port that never answered Hello was never a connection
                if was_connected {
                    let _ = event_tx_clone.send(DeviceEvent::Disconnected);
                }
                std::thread::sleep(RECONNECT_SETTLE_INTERVAL);
            }
        };
        std::thread::Builder::new()
            .name("opad-serial".into())
            .spawn(move || loop {
                // The worker never returns; only a panic ends it
                let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(&mut worker));
                let Err(panic) = outcome else {
                    continue;
                };
                let what = panic
                    .downcast_ref::<&str>()
                    .map(|s| s.to_string())
                    .or_else(|| panic.downcast_ref::<String>().cloned())
                    .unwrap_or_default();
                tracing::error!("The serial worker stopped ({what}); starting it again");
                supervisor_open.store(false, Ordering::SeqCst);
                if supervisor_conn.swap(false, Ordering::SeqCst) {
                    let _ = supervisor_events.send(DeviceEvent::Disconnected);
                }
                std::thread::sleep(RECONNECT_SETTLE_INTERVAL);
            })
            .expect("cannot start the serial worker thread");

        (
            Self {
                cmd_tx,
                event_tx,
                is_connected,
                is_paused,
                is_port_open,
                seq_counter,
                last_port,
                rehello,
                lost_writes,
                board_test,
                builtin_animations,
                restart,
                tap_rate_per_second,
                he_calibration,
                ota_chunk_max,
                he_live,
            },
            event_rx,
        )
    }

    /// Asks the worker to let go of the port. The worker reports the
    /// disconnect when it has (D1-05).
    pub fn pause(&self) {
        self.is_paused.store(true, Ordering::SeqCst);
    }

    /// Pause and wait until the worker has actually closed the serial port,
    /// so a flasher can open it without hitting EBUSY. Returns false on timeout.
    pub async fn pause_and_release(&self, timeout: Duration) -> bool {
        self.pause();
        let deadline = Instant::now() + timeout;
        while self.is_port_open.load(Ordering::SeqCst) {
            if Instant::now() >= deadline {
                return false;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        true
    }

    pub fn resume(&self) {
        self.is_paused.store(false, Ordering::SeqCst);
    }

    pub fn is_connected(&self) -> bool {
        self.is_connected.load(Ordering::SeqCst)
    }

    /// Whether the connected pad restarts on [`DeviceManager::restart_pad`].
    /// False for firmware predating it.
    pub fn supports_restart(&self) -> bool {
        self.restart.load(Ordering::SeqCst)
    }

    /// Whether the connected pad shows `FLAG_PER_SECOND` tap rates in keys
    /// per second. False for firmware predating it, which shows them per minute.
    pub fn supports_tap_rate_per_second(&self) -> bool {
        self.tap_rate_per_second.load(Ordering::SeqCst)
    }

    /// Whether the connected pad answers [`DeviceManager::run_board_test`].
    /// False for firmware predating the board test.
    pub fn supports_board_test(&self) -> bool {
        self.board_test.load(Ordering::SeqCst)
    }

    /// Whether the connected pad supports Hall Effect calibration
    /// (HelloAck.he_calibration). False for MX pads and older firmware.
    pub fn supports_he_calibration(&self) -> bool {
        self.he_calibration.load(Ordering::SeqCst)
    }

    /// Highest built-in result animation id the connected pad plays
    /// ([`DeviceManager::play_animation`]); 0 for firmware predating them.
    pub fn builtin_animations(&self) -> u32 {
        self.builtin_animations.load(Ordering::SeqCst)
    }

    /// Re-send Hello. The pad answers with a fresh HelloAck, which re-emits
    /// Ownership, Counters and Connected: how a subscriber that lagged and
    /// lost events rebuilds its view of the pad.
    pub fn rehandshake(&self) {
        self.rehello.store(true, Ordering::SeqCst);
    }

    /// Whether a message to the pad was lost since the last call. Data the
    /// pad shows (song, stars, ...) must then be sent again in full, or it
    /// stays missing until it next changes.
    pub fn take_lost_writes(&self) -> bool {
        self.lost_writes.swap(false, Ordering::SeqCst)
    }

    /// Serial port of the pad this manager last completed a handshake with.
    /// Kept across pause/disconnect so a flasher can find the pad even where
    /// the port carries no identifying strings (tier-2 discovery).
    pub fn port(&self) -> Option<String> {
        self.last_port.lock().clone()
    }

    pub fn subscribe(&self) -> broadcast::Receiver<DeviceEvent> {
        self.event_tx.subscribe()
    }

    fn next_seq(&self) -> u32 {
        self.seq_counter.fetch_add(1, Ordering::SeqCst)
    }

    fn send_msg(&self, msg: HostToDevice) -> Result<(), DeviceError> {
        if !self.is_connected.load(Ordering::SeqCst) {
            return Err(DeviceError::NotConnected);
        }
        self.cmd_tx.try_send(msg).map_err(|e| match e {
            mpsc::error::TrySendError::Full(_) => DeviceError::Busy,
            mpsc::error::TrySendError::Closed(_) => DeviceError::NotConnected,
        })
    }

    pub async fn send_time_sync(&self) -> Result<(), DeviceError> {
        let now = Local::now();
        let msg = HostToDevice {
            sequence_number: self.next_seq(),
            payload: Some(host_to_device::Payload::TimeSync(proto::TimeSync {
                year: now.year() as u32,
                month: now.month(),
                day: now.day(),
                hour: now.hour(),
                minute: now.minute(),
                second: now.second(),
            })),
        };
        self.send_msg(msg)
    }

    /// Records this install as the pad's owner (§W3-2).
    ///
    /// An NVS write on the device, so the firmware honours it only in IDLE.
    /// The host only ever sends it at connect time, which is already one.
    pub async fn claim_ownership(&self, owner_id: &[u8]) -> Result<(), DeviceError> {
        let msg = HostToDevice {
            sequence_number: self.next_seq(),
            payload: Some(host_to_device::Payload::ClaimOwnership(
                proto::ClaimOwnership {
                    owner_id: owner_id.to_vec(),
                },
            )),
        };
        self.send_msg(msg)
    }

    pub async fn send_config(&self, config: &DeviceConfig) -> Result<(), DeviceError> {
        let msg = HostToDevice {
            sequence_number: self.next_seq(),
            payload: Some(host_to_device::Payload::SetConfig(proto::SetConfig {
                config: Some(config_payload(config)),
            })),
        };
        self.send_msg(msg)
    }

    /// Send changed UI data source values, split to fit the device's 32-value messages
    pub async fn send_data_update(&self, values: &[(u8, SourceValue)]) -> Result<(), DeviceError> {
        const MAX_VALUES: usize = 32;
        const TEXT_MAX: usize = 64; // nanopb max_size, including NUL
        for chunk in values.chunks(MAX_VALUES) {
            let msg = HostToDevice {
                sequence_number: self.next_seq(),
                payload: Some(host_to_device::Payload::DataUpdate(proto::DataUpdate {
                    values: chunk
                        .iter()
                        .map(|(source, value)| proto::DataValue {
                            source: *source as u32,
                            value: Some(match value {
                                SourceValue::Number(n) => proto::data_value::Value::Number(*n),
                                SourceValue::Text(t) => {
                                    proto::data_value::Value::Text(fit_nanopb_string(t, TEXT_MAX))
                                }
                                SourceValue::Clear => proto::data_value::Value::Clear(true),
                            }),
                        })
                        .collect(),
                })),
            };
            self.send_msg(msg)?;
        }
        Ok(())
    }

    pub async fn reset_latency_stats(&self) -> Result<(), DeviceError> {
        let msg = HostToDevice {
            sequence_number: self.next_seq(),
            payload: Some(host_to_device::Payload::ResetLatencyStats(true)),
        };
        self.send_msg(msg)
    }

    /// Apply a screen layout on the device (it also stores it, unless playing)
    pub async fn send_layout(&self, screen: Screen, layout: &Layout) -> Result<(), DeviceError> {
        let msg = HostToDevice {
            sequence_number: self.next_seq(),
            payload: Some(host_to_device::Payload::SetLayout(proto::SetLayout {
                screen: screen.to_wire() as u32,
                background: layout.background,
                widgets: layout
                    .widgets
                    .iter()
                    .map(|w| proto::UiWidget {
                        kind: w.kind.to_wire() as u32,
                        source: w.source as u32,
                        font: w.font.to_wire() as u32,
                        align: w.align.to_wire() as u32,
                        x: w.x as i32,
                        y: w.y as i32,
                        w: w.w.max(0) as u32,
                        h: w.h.max(0) as u32,
                        fg: w.fg,
                        bg: w.bg,
                        accent: w.accent,
                        radius: w.radius as u32,
                        decimals: w.decimals as u32,
                        flags: w.flags as u32,
                        label: fit_nanopb_string(&w.label, opad_layout::LABEL_MAX_BYTES + 1),
                        suffix: fit_nanopb_string(&w.suffix, opad_layout::SUFFIX_MAX_BYTES + 1),
                    })
                    .collect(),
            })),
        };
        self.send_msg(msg)
    }

    /// Return a screen to the device's built-in layout
    pub async fn reset_layout(&self, screen: Screen) -> Result<(), DeviceError> {
        let msg = HostToDevice {
            sequence_number: self.next_seq(),
            payload: Some(host_to_device::Payload::ResetLayout(screen.to_wire() as u32)),
        };
        self.send_msg(msg)
    }

    /// Ask the device for a DeviceStatus (lifetime and current-map counters)
    pub async fn request_status(&self) -> Result<(), DeviceError> {
        let msg = HostToDevice {
            sequence_number: self.next_seq(),
            payload: Some(host_to_device::Payload::RequestStatus(true)),
        };
        self.send_msg(msg)
    }

    pub async fn request_logs(&self) -> Result<(), DeviceError> {
        let msg = HostToDevice {
            sequence_number: self.next_seq(),
            payload: Some(host_to_device::Payload::RequestLogs(true)),
        };
        self.send_msg(msg)
    }

    /// `osu_active`: volume swipes go to osu! (ignored by firmware without swipes)
    pub async fn send_host_status(
        &self,
        tosu_connected: bool,
        playing: bool,
        play_id: u32,
        osu_active: bool,
    ) -> Result<(), DeviceError> {
        let msg = HostToDevice {
            sequence_number: self.next_seq(),
            payload: Some(host_to_device::Payload::HostStatus(proto::HostStatus {
                tosu_connected,
                playing,
                play_id,
                osu_active,
            })),
        };
        self.send_msg(msg)
    }

    pub async fn send_counter_sync(
        &self,
        counters: &CounterState,
        force_restore: bool,
    ) -> Result<u32, DeviceError> {
        self.send_counter_sync_with_key3(counters, force_restore, None)
            .await
    }

    /// `send_counter_sync` that also sets key 3's lifetime count. `None`
    /// leaves the pad's as it is; firmware without key 3 ignores it.
    pub async fn send_counter_sync_with_key3(
        &self,
        counters: &CounterState,
        force_restore: bool,
        lifetime_key3: Option<u64>,
    ) -> Result<u32, DeviceError> {
        let seq = self.next_seq();
        let msg = HostToDevice {
            sequence_number: seq,
            payload: Some(host_to_device::Payload::CounterSync(
                proto::CounterSyncRequest {
                    target_state: Some(proto::CounterState {
                        device_id: counters.device_id.clone(),
                        counter_generation: counters.counter_generation,
                        lifetime_key1: counters.lifetime_key1,
                        lifetime_key2: counters.lifetime_key2,
                        lifetime_key3,
                    }),
                    force_restore,
                },
            )),
        };
        self.send_msg(msg)?;
        Ok(seq)
    }

    /// Ask the pad to test the carrier and module PCBs. It answers with
    /// `DeviceEvent::BoardTest`, or refuses in it while a map is played.
    pub async fn run_board_test(&self) -> Result<(), DeviceError> {
        let msg = HostToDevice {
            sequence_number: self.next_seq(),
            payload: Some(host_to_device::Payload::RunBoardTest(true)),
        };
        self.send_msg(msg)
    }

    /// Ask the pad to restart (it picks its key input for the module fitted
    /// then). It saves its counters and restarts once idle, never in a map or
    /// its cooldown; it does not answer, it reconnects.
    pub async fn restart_pad(&self) -> Result<(), DeviceError> {
        let msg = HostToDevice {
            sequence_number: self.next_seq(),
            payload: Some(host_to_device::Payload::Restart(true)),
        };
        self.send_msg(msg)
    }

    /// Ask the pad to start interactive Hall Effect calibration.
    pub async fn start_he_calibration(&self) -> Result<(), DeviceError> {
        let msg = HostToDevice {
            sequence_number: self.next_seq(),
            payload: Some(host_to_device::Payload::StartHeCalibration(true)),
        };
        self.send_msg(msg)
    }

    /// The connected pad streams the live key view (HelloAck.he_live). False
    /// for MX pads and firmware predating it.
    pub fn supports_he_live(&self) -> bool {
        self.he_live.supported.load(Ordering::SeqCst)
    }

    /// Keep the pad's live key view going (at most one request a second) and
    /// return its newest sample, if it is current. `None` while the pad sends
    /// nothing, e.g. during a map or its cooldown.
    pub fn he_live_poll(&self) -> Option<opad_model::HeLiveSample> {
        if !self.supports_he_live() {
            return None;
        }
        let due = {
            let mut at = self.he_live.requested_at.lock();
            let due = at.is_none_or(|t| t.elapsed() >= HE_LIVE_KEEPALIVE);
            if due {
                *at = Some(Instant::now());
            }
            due
        };
        if due {
            let msg = HostToDevice {
                sequence_number: self.next_seq(),
                payload: Some(host_to_device::Payload::HeLiveView(true)),
            };
            // A lost request only delays the stream until the next one
            let _ = self.send_msg(msg);
        }
        let latest = self.he_live.latest.lock();
        latest
            .as_ref()
            .filter(|(_, at)| at.elapsed() <= HE_LIVE_FRESH)
            .map(|(sample, _)| *sample)
    }

    /// Ask the pad to cancel active Hall Effect calibration.
    pub async fn cancel_he_calibration(&self) -> Result<(), DeviceError> {
        let msg = HostToDevice {
            sequence_number: self.next_seq(),
            payload: Some(host_to_device::Payload::CancelHeCalibration(true)),
        };
        self.send_msg(msg)
    }

    /// Largest firmware piece the connected pad takes over this connection
    /// (HelloAck.ota_chunk_max); 0 when it is flashed through the ROM
    /// bootloader instead, as firmware predating it is
    pub fn ota_chunk_max(&self) -> u32 {
        if !self.is_connected() {
            return 0;
        }
        self.ota_chunk_max.load(Ordering::SeqCst)
    }

    /// One step of a firmware update over USB ([`ota::update_over_usb`])
    pub fn send_ota(&self, payload: host_to_device::Payload) -> Result<(), DeviceError> {
        let msg = HostToDevice {
            sequence_number: self.next_seq(),
            payload: Some(payload),
        };
        self.send_msg(msg)
    }

    /// Play a result animation over the pad's screen (0 stops it). The pad
    /// ignores it while a map is played.
    pub async fn play_animation(&self, animation: u32, grade: &str) -> Result<(), DeviceError> {
        let msg = HostToDevice {
            sequence_number: self.next_seq(),
            payload: Some(host_to_device::Payload::PlayAnimation(
                proto::PlayAnimation {
                    animation,
                    grade: grade.to_string(),
                },
            )),
        };
        self.send_msg(msg)
    }

    pub async fn send_detect_pin(
        &self,
        key_id: u32,
        timeout_ms: u32,
        exclude_gpio: u32,
    ) -> Result<(), DeviceError> {
        let msg = HostToDevice {
            sequence_number: self.next_seq(),
            payload: Some(host_to_device::Payload::DetectPin(
                proto::DetectPinRequest {
                    key_id,
                    timeout_ms,
                    exclude_gpio,
                },
            )),
        };
        self.send_msg(msg)
    }
}

/// Truncate to fit a nanopb fixed `char[max_size]` field (max_size - 1 bytes + NUL).
/// nanopb rejects the whole message if a string is too long, which would freeze the display.
fn fit_nanopb_string(s: &str, max_size: usize) -> String {
    let limit = max_size - 1;
    if s.len() <= limit {
        return s.to_string();
    }
    let mut end = limit;
    while !s.is_char_boundary(end) {
        end -= 1;
    }
    s[..end].to_string()
}

/// A Hall Effect key's settings as the pad reports them
fn he_key_from(k: &proto::HeKeySettings) -> HeKeyConfig {
    HeKeyConfig::from_wire(HeWireFields {
        actuation: k.actuation,
        release_hyst: k.release_hyst,
        top_reset: k.top_reset,
        rt_press: k.rt_press,
        rt_release: k.rt_release,
        bottom_dead_zone: k.bottom_dead_zone,
        rt_mode: k.rt_mode as u32,
        allow_below_noise_floor: k.allow_below_noise_floor,
    })
}

/// What a SetConfig carries for a Hall Effect key
fn he_key_to(k: &HeKeyConfig) -> proto::HeKeySettings {
    let f = k.to_wire();
    proto::HeKeySettings {
        actuation: f.actuation,
        release_hyst: f.release_hyst,
        top_reset: f.top_reset,
        rt_press: f.rt_press,
        rt_release: f.rt_release,
        bottom_dead_zone: f.bottom_dead_zone,
        rt_mode: f.rt_mode as i32,
        allow_below_noise_floor: f.allow_below_noise_floor,
    }
}

/// The config a HelloAck or ConfigAck reports. What older firmware leaves
/// out reads as the defaults `opad_model::pad_contract` names. The pad does
/// not store the tosu endpoint or the result animations, so they are the
/// defaults here; the daemon puts the PC's own back (runtime.rs
/// DeviceConnected).
fn device_config_from(c: &proto::ConfigPayload) -> DeviceConfig {
    DeviceConfig {
        key1_hid_usage: c.key1_hid_usage,
        key2_hid_usage: c.key2_hid_usage,
        debounce_us: c.debounce_us,
        brightness: c.brightness,
        display_sleep_seconds: c.display_sleep_seconds,
        gameplay_display_hz: c.gameplay_display_hz,
        tosu_endpoint: DeviceConfig::default().tosu_endpoint,
        key1_gpio: contract::key_gpio_from_wire(c.key1_gpio, contract::DEFAULT_KEY1_GPIO),
        key2_gpio: contract::key_gpio_from_wire(c.key2_gpio, contract::DEFAULT_KEY2_GPIO),
        swipe_left_action: SwipeAction::from_wire_or(
            c.swipe_left_action as u32,
            contract::DEFAULT_SWIPE_LEFT,
        ),
        swipe_right_action: SwipeAction::from_wire_or(
            c.swipe_right_action as u32,
            contract::DEFAULT_SWIPE_RIGHT,
        ),
        swipe_left_key: c.swipe_left_key,
        swipe_right_key: c.swipe_right_key,
        swipe_up_action: SwipeAction::from_wire_or(
            c.swipe_up_action as u32,
            contract::DEFAULT_SWIPE_UP,
        ),
        swipe_down_action: SwipeAction::from_wire_or(
            c.swipe_down_action as u32,
            contract::DEFAULT_SWIPE_DOWN,
        ),
        swipe_up_key: c.swipe_up_key,
        swipe_down_key: c.swipe_down_key,
        swipe_up_modifiers: c.swipe_up_modifiers,
        swipe_down_modifiers: c.swipe_down_modifiers,
        swipe_left_modifiers: c.swipe_left_modifiers,
        swipe_right_modifiers: c.swipe_right_modifiers,
        result_animations: Default::default(),
        key1_he: c.key1_he.as_ref().map(he_key_from),
        key2_he: c.key2_he.as_ref().map(he_key_from),
        key3_hid_usage: contract::key3_hid_usage_from_wire(c.key3_hid_usage),
        key3_he: c.key3_he.as_ref().map(he_key_from),
        game_keys: contract::game_keys_from_wire(c.game_keys),
    }
}

/// The ConfigPayload a SetConfig carries for `config`. A swipe action or
/// rapid trigger mode this app does not know (set by newer firmware) goes as
/// 0, "keep current", so saving never replaces it with this app's default.
/// Firmware without swipes or key 3 skips those fields.
fn config_payload(config: &DeviceConfig) -> proto::ConfigPayload {
    proto::ConfigPayload {
        key1_hid_usage: config.key1_hid_usage,
        key2_hid_usage: config.key2_hid_usage,
        debounce_us: config.debounce_us,
        brightness: config.brightness,
        display_sleep_seconds: config.display_sleep_seconds,
        gameplay_display_hz: config.gameplay_display_hz,
        #[allow(deprecated)]
        press_color_rgb: 0,
        key1_gpio: config.key1_gpio,
        key2_gpio: config.key2_gpio,
        swipe_left_action: config.swipe_left_action.to_wire() as i32,
        swipe_right_action: config.swipe_right_action.to_wire() as i32,
        swipe_left_key: config.swipe_left_key,
        swipe_right_key: config.swipe_right_key,
        swipe_up_action: config.swipe_up_action.to_wire() as i32,
        swipe_down_action: config.swipe_down_action.to_wire() as i32,
        swipe_up_key: config.swipe_up_key,
        swipe_down_key: config.swipe_down_key,
        swipe_up_modifiers: config.swipe_up_modifiers,
        swipe_down_modifiers: config.swipe_down_modifiers,
        swipe_left_modifiers: config.swipe_left_modifiers,
        swipe_right_modifiers: config.swipe_right_modifiers,
        key1_he: config.key1_he.as_ref().map(he_key_to),
        key2_he: config.key2_he.as_ref().map(he_key_to),
        key3_hid_usage: Some(config.key3_hid_usage),
        key3_he: config.key3_he.as_ref().map(he_key_to),
        game_keys: Some(config.game_keys),
    }
}

fn input_module_from(m: i32) -> InputModule {
    match proto::InputModule::try_from(m) {
        Ok(proto::InputModule::None) => InputModule::None,
        // The modules made before V3: the pad reads no keys from them
        Ok(proto::InputModule::Mx | proto::InputModule::HallEffect) => InputModule::Prototype,
        Ok(proto::InputModule::HallEffectV3) => InputModule::HallEffectV3,
        Ok(proto::InputModule::MxV3) => InputModule::MxV3,
        // 0: firmware that predates the field
        Ok(proto::InputModule::Unknown) => InputModule::Unknown,
        // Newer than this app (D7-I5)
        Err(_) => InputModule::Other(m as u32),
    }
}

fn board_test_report_from(r: &proto::BoardTestResult) -> BoardTestReport {
    // -1 is "not measured" on the wire
    let mv = |v: i32| u32::try_from(v).ok();
    BoardTestReport {
        ran: r.ran,
        message: r.message.clone(),
        boot_module: input_module_from(r.boot_module),
        module: input_module_from(r.module),
        id_mv: mv(r.id_mv),
        id_loaded_mv: mv(r.id_loaded_mv),
        key1_gpio: r.key1_gpio,
        key2_gpio: r.key2_gpio,
        keys_enabled: r.keys_enabled,
        tested_gpios: r.tested_gpios,
        high_with_pullup: r.high_with_pullup,
        high_with_pulldown: r.high_with_pulldown,
        cable_reversed: r.cable_reversed,
        he_adc: r.he_adc.as_ref().map(he_adc_report_from),
    }
}

fn he_adc_report_from(a: &proto::HeAdcTest) -> HeAdcReport {
    // -1 is "not read" on the wire
    let status = |v: i32| u8::try_from(v).ok();
    HeAdcReport {
        ran: a.ran,
        message: a.message.clone(),
        sclk_hz: a.sclk_hz,
        status_after_reset: status(a.status_after_reset),
        status_after_clear: status(a.status_after_clear),
        walk_writes: a.walk_writes,
        walk_mismatches: a.walk_mismatches,
        walk_wrong_bits: a.walk_wrong_bits as u8,
        cal_done: a.cal_done,
        status_end: status(a.status_end),
        speeds: a
            .speeds
            .iter()
            .map(|s| HeAdcSpeed {
                sclk_hz: s.sclk_hz,
                frames: s.frames,
                errors: s.errors,
            })
            .collect(),
        channels: a
            .channels
            .iter()
            .map(|c| HeAdcChannel {
                ain: c.ain,
                samples: c.samples,
                min: c.min,
                max: c.max,
                mean_x16: c.mean_x16,
                noise_x100: c.noise_x100,
            })
            .collect(),
    }
}

fn handle_device_message(msg: &DeviceToHost, tx: &broadcast::Sender<DeviceEvent>) {
    if let Some(payload) = &msg.payload {
        match payload {
            proto::device_to_host::Payload::HelloAck(ack) => {
                let info = DeviceInfo {
                    // 0 from firmware predating key 3
                    key_count: ack.key_count.max(2),
                    device_id: canonical_device_id(&ack.device_id),
                    board_profile: ack.board_profile.clone(),
                    firmware_version: ack.firmware_version.clone(),
                    protocol_version: ack.protocol_version,
                    // Empty on firmware predating §U-3a; `None` says "unknown"
                    // rather than inventing a slot name for it
                    running_partition: (!ack.running_partition.is_empty())
                        .then(|| ack.running_partition.clone()),
                    he_input: ack.he_input,
                    he_calibration: ack.he_calibration,
                    // Unknown (0) from firmware predating it
                    input_module: input_module_from(ack.input_module),
                };
                // Ownership first, then counters: the connect handler decides
                // between known pad, new pad, replacement and takeover from
                // all three, so every one must already be this pad's rather
                // than the last pad's (R3, §W3-3).
                let _ = tx.send(DeviceEvent::Ownership {
                    owner_id: ack.owner_id.clone(),
                });
                let _ = tx.send(DeviceEvent::Counters(CounterState {
                    device_id: canonical_device_id(&ack.device_id),
                    counter_generation: ack.counter_generation,
                    lifetime_key1: ack.lifetime_key1,
                    lifetime_key2: ack.lifetime_key2,
                    map_key1: 0,
                    map_key2: 0,
                }));
                let _ = tx.send(DeviceEvent::KeyPressTimes(ack.key_press_times));
                let cfg_opt = ack.current_config.as_ref().map(device_config_from);
                let _ = tx.send(DeviceEvent::Connected(info, cfg_opt));
            }
            proto::device_to_host::Payload::Status(st) => {
                let _ = tx.send(DeviceEvent::StatusUpdate(*st));
                let _ = tx.send(DeviceEvent::Counters(CounterState {
                    device_id: "".to_string(),
                    counter_generation: 0,
                    lifetime_key1: st.lifetime_key1,
                    lifetime_key2: st.lifetime_key2,
                    map_key1: st.map_key1,
                    map_key2: st.map_key2,
                }));
            }
            proto::device_to_host::Payload::CounterSyncResp(resp) => {
                let st_opt = resp.synchronized_state.as_ref().map(|st| CounterState {
                    device_id: canonical_device_id(&st.device_id),
                    counter_generation: st.counter_generation,
                    lifetime_key1: st.lifetime_key1,
                    lifetime_key2: st.lifetime_key2,
                    map_key1: 0,
                    map_key2: 0,
                });
                let _ = tx.send(DeviceEvent::CounterSyncResult {
                    seq: msg.sequence_number,
                    success: resp.success,
                    message: resp.message.clone(),
                    state: st_opt.clone(),
                });
                if let Some(st) = st_opt {
                    let _ = tx.send(DeviceEvent::Counters(st));
                }
            }
            proto::device_to_host::Payload::ConfigAck(ack) => {
                let cfg_opt = ack.current_config.as_ref().map(device_config_from);
                let _ = tx.send(DeviceEvent::ConfigAck {
                    seq: msg.sequence_number,
                    success: ack.success,
                    message: ack.message.clone(),
                    current_config: cfg_opt,
                });
            }
            proto::device_to_host::Payload::LogBatch(batch) => {
                let _ = tx.send(DeviceEvent::LogBatch(batch.clone()));
            }
            proto::device_to_host::Payload::LayoutAck(ack) => {
                let _ = tx.send(DeviceEvent::LayoutAck {
                    screen: ack.screen.min(u8::MAX as u32) as u8,
                    success: ack.success,
                    message: ack.message.clone(),
                });
            }
            proto::device_to_host::Payload::DetectPinResp(resp) => {
                let _ = tx.send(DeviceEvent::PinDetected {
                    key_id: resp.key_id,
                    gpio: resp.gpio,
                    success: resp.success,
                });
            }
            proto::device_to_host::Payload::BoardTest(r) => {
                let _ = tx.send(DeviceEvent::BoardTest(board_test_report_from(r)));
            }
            proto::device_to_host::Payload::KeyPresses(batch) => {
                let _ = tx.send(DeviceEvent::KeyPresses {
                    now_us: batch.now_us,
                    presses: batch
                        .presses
                        .iter()
                        // The pad sends game keys only (ConfigPayload.game_keys)
                        .filter(|p| (1..=3).contains(&p.key))
                        .map(|p| (p.key as u8, p.t_us))
                        .collect(),
                    dropped: batch.dropped,
                    received: Instant::now(),
                });
            }
            // The reader keeps live samples for he_live_poll before this point
            proto::device_to_host::Payload::HeLiveSample(_) => {}
            proto::device_to_host::Payload::OtaStatus(st) => {
                let _ = tx.send(DeviceEvent::OtaStatus(st.clone()));
            }
            proto::device_to_host::Payload::HeCalibrationProgress(prog) => {
                let _ = tx.send(DeviceEvent::HeCalibrationProgress(prog.clone()));
            }
            proto::device_to_host::Payload::ClaimOwnershipAck(ack) => {
                let _ = tx.send(DeviceEvent::ClaimOwnershipAck {
                    seq: msg.sequence_number,
                    success: ack.success,
                    message: ack.message.clone(),
                });
            }
        }
    }
}

/// What to check when the pad's port exists but will not open.
fn open_error_hint(e: &serialport::Error) -> &'static str {
    match e.kind() {
        serialport::ErrorKind::Io(std::io::ErrorKind::PermissionDenied) => {
            if cfg!(target_os = "linux") {
                ". Permission denied: the udev rule (70-opad.rules) should give the \
                 logged-in user access; check it is installed and `getfacl` on the port \
                 lists your user"
            } else {
                ". Access denied: another program probably has the port open"
            }
        }
        serialport::ErrorKind::NoDevice => ". The port went away while opening it",
        _ => "",
    }
}

/// `OPAD-…`, or `OSUPAD-…` from firmware up to 1.0.0-rc
pub fn is_opad_device_id(id: &str) -> bool {
    opad_model::device_id_suffix(id).is_some()
}

/// What a port's USB descriptor strings say about it.
#[derive(Debug, PartialEq, Eq)]
enum PortClass {
    /// OPad VID and an OPad product or serial string (tier 1)
    Opad,
    /// Worth a Hello probe: OPad VID without strings, or no USB info at all
    Probe { known_vid: bool },
    /// Something else, identified as such, or a port never to be touched
    Skip,
}

fn is_system_port(name: &str) -> bool {
    let upper = name.to_ascii_uppercase();
    upper == "COM1" || upper == "COM2" || name.starts_with("/dev/ttyS")
}

fn classify_port(name: &str, port_type: &SerialPortType) -> PortClass {
    if is_system_port(name) {
        return PortClass::Skip;
    }
    match port_type {
        SerialPortType::UsbPort(info) => {
            // The ROM bootloader: opening it toggles DTR/RTS, which resets the
            // chip out of download mode mid-flash
            if info.vid == ESPRESSIF_VID && info.pid == ESP_ROM_BOOTLOADER_PID {
                return PortClass::Skip;
            }
            let known_vid = info.vid == ESPRESSIF_VID;
            let product_says = info.product.as_deref().map(|p| p.contains("OPad"));
            let serial_says = info.serial_number.as_deref().map(is_opad_device_id);
            if known_vid && (product_says == Some(true) || serial_says == Some(true)) {
                PortClass::Opad
            } else if known_vid && product_says.is_none() && serial_says.is_none() {
                // Windows often reports neither string for composite devices.
                // Only Espressif's VID: a port of another maker can never be a
                // pad, and opening it can reset that board (D1-04).
                PortClass::Probe { known_vid }
            } else {
                PortClass::Skip
            }
        }
        // Linux ports whose sysfs parent could not be read
        SerialPortType::Unknown => PortClass::Probe { known_vid: false },
        SerialPortType::BluetoothPort | SerialPortType::PciPort => PortClass::Skip,
    }
}

/// Finds the serial port of the OPad running its application firmware from
/// its USB descriptors alone (tier 1). Never opens a port, so it is safe to
/// call while the daemon holds the pad; it can miss a pad whose strings the
/// platform does not report, which [`DeviceManager::port`] covers.
pub fn find_target_port() -> Option<String> {
    serialport::available_ports()
        .ok()?
        .into_iter()
        .find(|p| classify_port(&p.port_name, &p.port_type) == PortClass::Opad)
        .map(|p| p.port_name)
}

/// When each tier-2 candidate was last probed, so ports are not hammered.
#[derive(Default)]
struct ProbeHistory {
    last_probe: HashMap<String, Instant>,
}

impl ProbeHistory {
    fn due(&self, name: &str, known_vid: bool) -> bool {
        match self.last_probe.get(name) {
            None => true,
            Some(t) => known_vid && t.elapsed() >= PROBE_RETRY_KNOWN_VID,
        }
    }
}

/// Tier 1, then tier 2: ports that might be a pad are opened and sent Hello,
/// and only one that answers with an OPAD- device_id is returned.
fn discover_port(probes: &mut ProbeHistory) -> Option<String> {
    let ports = serialport::available_ports().ok()?;
    // Forget ports that went away, so a replugged one is probed afresh
    probes
        .last_probe
        .retain(|name, _| ports.iter().any(|p| &p.port_name == name));

    let mut candidates = Vec::new();
    for p in &ports {
        match classify_port(&p.port_name, &p.port_type) {
            PortClass::Opad => return Some(p.port_name.clone()),
            PortClass::Probe { known_vid } if probes.due(&p.port_name, known_vid) => {
                candidates.push(p.port_name.clone())
            }
            _ => {}
        }
    }
    for name in candidates {
        probes.last_probe.insert(name.clone(), Instant::now());
        if probe_port(&name) {
            info!("{} answered Hello as an OPad", name);
            return Some(name);
        }
    }
    None
}

/// Opens `path` and runs the worker's [`Handshake`] on it for
/// [`PROBE_HELLOS`] Hellos; true if it answers with an OPad HelloAck.
fn probe_port(path: &str) -> bool {
    let Ok(mut port) = serialport::new(path, 115200)
        .timeout(WORKER_READ_TIMEOUT)
        .open()
    else {
        return false;
    };
    let _ = port.write_data_terminal_ready(true);
    let _ = port.write_request_to_send(true);
    probe_handshake(&mut port).is_some()
}

/// The slot the pad on `path` runs from ("ota_0"/"ota_1"), asked with one
/// Hello the way the discovery probe does. `None` when nothing answers or
/// the firmware does not report it. For `opadctl flash` without a daemon.
pub fn running_partition(path: &str) -> Option<String> {
    let mut port = serialport::new(path, 115200)
        .timeout(WORKER_READ_TIMEOUT)
        .open()
        .ok()?;
    let _ = port.write_data_terminal_ready(true);
    let _ = port.write_request_to_send(true);
    let (ack, _) = probe_handshake(&mut port)?;
    (!ack.running_partition.is_empty()).then_some(ack.running_partition)
}

/// The probe's drive of [`Handshake`]: the worker's cadence and framing order
/// (marked at 0 ms, legacy at 400 ms), ending when a third Hello would be due
/// (~800 ms), so each framing gets a full [`HELLO_RETRY`] to answer. Returns
/// the OPad's HelloAck and the framing it answered in. Any other HelloAck
/// ends the probe: the port is something else speaking this protocol.
fn probe_handshake(
    port: &mut Box<dyn serialport::SerialPort>,
) -> Option<(proto::HelloAck, Framing)> {
    let mut handshake = Handshake::default();
    let mut buf = BytesMut::with_capacity(1024);
    let mut raw = [0u8; 512];
    loop {
        let now = Instant::now();
        if handshake.retry_due(now) && probe_exhausted(handshake.unanswered) {
            return None;
        }
        match handshake.step(now, false, false) {
            HelloStep::Wait => {}
            HelloStep::Send(framing) => {
                if write_hello(port, framing).is_err() {
                    return None;
                }
            }
            // Only after HELLOS_BEFORE_REOPEN, far past PROBE_HELLOS
            HelloStep::ReopenHeld | HelloStep::Drop => return None,
        }
        match port.read(&mut raw) {
            Ok(n) if n > 0 => buf.extend_from_slice(&raw[..n]),
            Ok(_) => {}
            Err(ref e) if e.kind() == std::io::ErrorKind::TimedOut => {}
            Err(_) => return None,
        }
        loop {
            match decode_device_message_framed(&mut buf, handshake.framing) {
                Ok(Some((
                    DeviceToHost {
                        payload: Some(proto::device_to_host::Payload::HelloAck(ack)),
                        ..
                    },
                    framing,
                ))) => {
                    return is_opad_device_id(&ack.device_id).then_some((ack, framing));
                }
                Ok(Some(_)) | Err(_) => continue,
                Ok(None) => break,
            }
        }
    }
}

/// A frame that did not all go out. `partial`: some of it did, so the pad's
/// parser holds half a frame that the next bytes would complete.
#[derive(Debug)]
struct WriteFailed {
    error: std::io::Error,
    partial: bool,
}

impl std::fmt::Display for WriteFailed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if self.partial {
            write!(f, "{} (frame cut short)", self.error)
        } else {
            self.error.fmt(f)
        }
    }
}

/// Writes a whole frame, continuing after the port's short timeout until
/// `deadline` has passed
fn write_frame(port: &mut dyn Write, frame: &[u8], deadline: Duration) -> Result<(), WriteFailed> {
    let until = Instant::now() + deadline;
    let mut rest = frame;
    let failed = |error: std::io::Error, rest: &[u8]| WriteFailed {
        error,
        partial: !rest.is_empty() && rest.len() < frame.len(),
    };
    while !rest.is_empty() {
        match port.write(rest) {
            Ok(0) => return Err(failed(std::io::ErrorKind::WriteZero.into(), rest)),
            Ok(n) => rest = &rest[n..],
            Err(e)
                if matches!(
                    e.kind(),
                    std::io::ErrorKind::TimedOut
                        | std::io::ErrorKind::WouldBlock
                        | std::io::ErrorKind::Interrupted
                ) && Instant::now() < until => {}
            Err(e) => return Err(failed(e, rest)),
        }
    }
    port.flush().map_err(|error| WriteFailed {
        error,
        partial: false,
    })
}

/// What the worker does after a frame failed to go out
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum WriteRecovery {
    /// Nothing went out: the pad's parser is still at a frame boundary
    Keep,
    /// See [`HelloDue::ReopenHeld`]: close and reopen the port, whose DTR drop
    /// resets the pad's parser, still reporting the pad as connected
    ReopenHeld,
    /// Close and reopen the port, as [`HelloDue::Drop`]
    Reopen,
}

/// Half a frame on the wire would make the pad read the next frames as the
/// rest of it, so the port is reopened before anything else is written. A
/// connected pad gets one held reopen, as an unanswered Hello does.
fn after_write_failure(partial: bool, connected: bool, held: bool) -> WriteRecovery {
    if !partial {
        WriteRecovery::Keep
    } else if connected && !held {
        WriteRecovery::ReopenHeld
    } else {
        WriteRecovery::Reopen
    }
}

/// When the partial frame left at the head of the read buffer started:
/// `len_before` bytes were buffered, `fed` were added and `len_after` remain
/// after decoding. A frame (or junk) consumed means the bytes now at the head
/// are a new partial, so the stale timer starts again (D1-03).
fn track_partial(
    since: Option<Instant>,
    len_before: usize,
    fed: usize,
    len_after: usize,
    now: Instant,
) -> Option<Instant> {
    if len_after == 0 {
        None
    } else if since.is_none() || len_before == 0 || len_before + fed > len_after {
        Some(now)
    } else {
        since
    }
}

/// Sends a Hello in `framing`, with the same deadline as any other frame
fn write_hello(
    port: &mut Box<dyn serialport::SerialPort>,
    framing: Framing,
) -> Result<(), WriteFailed> {
    let hello = encode_host_message_as(&hello_message(), framing).map_err(|e| WriteFailed {
        error: std::io::Error::other(e.to_string()),
        partial: false,
    })?;
    write_frame(&mut **port, &hello, WRITE_DEADLINE)
}

fn hello_message() -> HostToDevice {
    HostToDevice {
        sequence_number: 1,
        payload: Some(host_to_device::Payload::Hello(proto::Hello {
            protocol_version: opad_protocol::DEVICE_PROTOCOL_VERSION,
            // opad.options: client_version max_size:32. Firmware reads
            // neither field today; a future one can go by them
            client_version: fit_nanopb_string(env!("CARGO_PKG_VERSION"), 32),
            he_calibration: true,
            // Answered with HelloAck.frame_crc by firmware that reads them
            frame_crc: true,
            config_revision: opad_protocol::CONFIG_REVISION,
            // Firmware that answers ClaimOwnership does so only when asked
            claim_ownership_ack: true,
        })),
    }
}

/// Where a pad sits, recorded from its app port before it is rebooted into the
/// ROM bootloader, so the bootloader port can be matched to the same chip.
///
/// 303a:1001 is the USB-Serial-JTAG of every ESP32-S3/C3/C6/H2, so "any
/// bootloader port" can be someone else's dev board.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PadLocation {
    /// Chip MAC as 12 uppercase hex digits: the app's serial is OPAD-<MAC>,
    /// the ROM's is the same MAC written XX:XX:XX:XX:XX:XX
    pub mac: Option<String>,
    /// Physical USB path (Linux sysfs, e.g. "1-3"); the bootloader re-enumerates
    /// on the same one
    pub usb_path: Option<String>,
}

/// A ROM bootloader port and what identifies it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BootloaderPort {
    pub name: String,
    pub location: PadLocation,
}

#[derive(Debug, PartialEq, Eq)]
pub enum BootloaderMatch {
    Found(String),
    None,
    /// Several bootloader ports could be this pad; the caller must name one
    Ambiguous(Vec<String>),
}

fn normalize_mac(s: &str) -> Option<String> {
    let hex: String = s.chars().filter(|c| *c != ':' && *c != '-').collect();
    (hex.len() == 12 && hex.chars().all(|c| c.is_ascii_hexdigit()))
        .then(|| hex.to_ascii_uppercase())
}

#[cfg(target_os = "linux")]
fn usb_path_of(port_name: &str) -> Option<String> {
    // /sys/class/tty/ttyACM0/device -> .../usb1/1-3/1-3:1.1; the parent of the
    // interface directory is the physical device
    let tty = std::path::Path::new(port_name).file_name()?;
    let iface = std::fs::canonicalize(
        std::path::Path::new("/sys/class/tty")
            .join(tty)
            .join("device"),
    )
    .ok()?;
    let dev = iface.parent()?.file_name()?.to_str()?;
    Some(dev.to_string())
}

#[cfg(not(target_os = "linux"))]
fn usb_path_of(_port_name: &str) -> Option<String> {
    None
}

/// Where the pad behind `app_port` sits. `device_id` (from HelloAck) supplies
/// the MAC when the platform does not report the USB serial string.
pub fn locate_pad(app_port: &str, device_id: Option<&str>) -> PadLocation {
    let serial = serialport::available_ports().ok().and_then(|ports| {
        ports
            .into_iter()
            .find(|p| p.port_name == app_port)
            .and_then(|p| match p.port_type {
                SerialPortType::UsbPort(info) => info.serial_number,
                _ => None,
            })
    });
    PadLocation {
        mac: pad_mac(serial.as_deref(), device_id),
        usb_path: usb_path_of(app_port),
    }
}

/// The pad's MAC from its `OPAD-` USB serial, else from the HelloAck
/// `device_id`. A serial that is not an `OPAD-` string (Windows can report a
/// composite-device instance id) does not hide the `device_id`.
fn pad_mac(serial: Option<&str>, device_id: Option<&str>) -> Option<String> {
    let mac_of = |id: Option<&str>| {
        id.and_then(opad_model::device_id_suffix)
            .and_then(normalize_mac)
    };
    mac_of(serial).or_else(|| mac_of(device_id))
}

/// Every connected ESP ROM bootloader (303a:1001) port.
pub fn bootloader_ports() -> Vec<BootloaderPort> {
    serialport::available_ports()
        .unwrap_or_default()
        .into_iter()
        .filter_map(|p| match p.port_type {
            SerialPortType::UsbPort(info)
                if info.vid == ESPRESSIF_VID && info.pid == ESP_ROM_BOOTLOADER_PID =>
            {
                Some(BootloaderPort {
                    location: PadLocation {
                        mac: info.serial_number.as_deref().and_then(normalize_mac),
                        usb_path: usb_path_of(&p.port_name),
                    },
                    name: p.port_name,
                })
            }
            _ => None,
        })
        .collect()
}

fn differs(a: &Option<String>, b: &Option<String>) -> bool {
    matches!((a, b), (Some(a), Some(b)) if a != b)
}

fn same(a: &Option<String>, b: &Option<String>) -> bool {
    matches!((a, b), (Some(a), Some(b)) if a == b)
}

/// Picks the bootloader port that is `pad`.
///
/// A MAC or USB-path match wins. A port that contradicts either is someone
/// else's. What is left — ports that cannot be compared — is accepted only if
/// exactly one of them appeared since `preexisting` was taken, i.e. came up
/// because this pad was just rebooted.
pub fn select_bootloader_port(
    candidates: &[BootloaderPort],
    pad: &PadLocation,
    preexisting: &[String],
) -> BootloaderMatch {
    if let Some(c) = candidates
        .iter()
        .find(|c| same(&c.location.mac, &pad.mac) || same(&c.location.usb_path, &pad.usb_path))
    {
        return BootloaderMatch::Found(c.name.clone());
    }
    let unproven: Vec<&BootloaderPort> = candidates
        .iter()
        .filter(|c| {
            !differs(&c.location.mac, &pad.mac) && !differs(&c.location.usb_path, &pad.usb_path)
        })
        .filter(|c| !preexisting.contains(&c.name))
        .collect();
    match unproven.as_slice() {
        [] => BootloaderMatch::None,
        [one] => BootloaderMatch::Found(one.name.clone()),
        many => BootloaderMatch::Ambiguous(many.iter().map(|c| c.name.clone()).collect()),
    }
}

#[cfg(test)]
mod tests {
    use super::{
        accept_frame, canonical_device_id, classify_port, device_config_from, fit_nanopb_string,
        handle_device_message, hello_due, hello_message, host_to_device, is_opad_device_id,
        normalize_mac, pad_mac, probe_exhausted, proto, select_bootloader_port, BootloaderMatch,
        BootloaderPort, DeviceConfig, DeviceEvent, Handshake, HelloDue, HelloStep, PadLocation,
        PortClass, ProbeHistory, SwipeAction, HELLOS_BEFORE_REOPEN, HELLO_RETRY,
        PORT_SCAN_INTERVAL, PROBE_HELLOS, PROBE_RETRY_KNOWN_VID, RECONNECT_SETTLE_INTERVAL,
    };
    use opad_protocol::Framing;

    #[test]
    fn hello_names_this_app_and_its_protocol() {
        let Some(host_to_device::Payload::Hello(hello)) = hello_message().payload else {
            panic!("not a Hello");
        };
        assert_eq!(
            hello.protocol_version,
            opad_protocol::DEVICE_PROTOCOL_VERSION
        );
        assert_eq!(hello.client_version, env!("CARGO_PKG_VERSION"));
    }
    use serialport::SerialPortType;
    use std::time::{Duration, Instant};

    /// §W1-2 acceptance: with the daemon already running, plugging the pad in
    /// connects within 2 s. The worst case is a plug landing just after a scan
    /// while the loop is still serving the settle delay from the unplug, so
    /// these two intervals are the whole budget — pinned here so a future edit
    /// cannot quietly spend it.
    #[test]
    fn hotplug_detection_fits_its_two_second_budget() {
        assert!(
            PORT_SCAN_INTERVAL + RECONNECT_SETTLE_INTERVAL < Duration::from_secs(2),
            "hotplug detection must stay under the 2 s acceptance"
        );
    }

    /// DD#2: a re-Hello on an established connection must not swallow the
    /// CounterSyncResp or LayoutAck already on its way
    #[test]
    fn frames_in_flight_survive_a_re_hello() {
        assert!(
            !accept_frame(false, false, false),
            "new port: HelloAck first"
        );
        assert!(accept_frame(true, true, true));
        assert!(
            accept_frame(false, true, true),
            "connected pad mid-re-Hello: still delivered"
        );
        assert!(
            !accept_frame(false, true, false),
            "port reopened to recover: HelloAck first again"
        );
    }

    /// DD#3: unanswered re-Hellos reopen the port once, then disconnect,
    /// whether or not the pad's framing was known
    #[test]
    fn unanswered_hellos_reopen_once_then_disconnect() {
        let n = HELLOS_BEFORE_REOPEN;
        assert_eq!(hello_due(0, true, false), HelloDue::Send);
        assert_eq!(hello_due(n - 1, true, false), HelloDue::Send);
        assert_eq!(hello_due(n, true, false), HelloDue::ReopenHeld);
        assert_eq!(hello_due(n - 1, true, true), HelloDue::Send);
        assert_eq!(hello_due(n, true, true), HelloDue::Drop);
        // Never connected: plain reopen, nothing to report upstream
        assert_eq!(hello_due(n, false, false), HelloDue::Drop);
    }

    /// R3, and §W3-3 which inherits it: the connect handler decides known pad
    /// vs new pad vs replacement vs takeover, so the owner and the counters
    /// must both already be *this* pad's when `Connected` arrives.
    #[test]
    fn hello_ack_emits_ownership_and_counters_before_connected() {
        let (tx, mut rx) = tokio::sync::broadcast::channel(8);
        let msg = proto::DeviceToHost {
            sequence_number: 1,
            payload: Some(proto::device_to_host::Payload::HelloAck(proto::HelloAck {
                protocol_version: 1,
                device_id: "OPAD-NEW".to_string(),
                counter_generation: 1,
                lifetime_key1: 3,
                lifetime_key2: 4,
                owner_id: vec![7u8; 16],
                ..Default::default()
            })),
        };
        handle_device_message(&msg, &tx);
        assert!(
            matches!(rx.try_recv(), Ok(DeviceEvent::Ownership { owner_id }) if owner_id == vec![7u8; 16])
        );
        assert!(matches!(rx.try_recv(), Ok(DeviceEvent::Counters(c)) if c.device_id == "OPAD-NEW"));
        // Firmware predating key press times leaves the field false
        assert!(matches!(
            rx.try_recv(),
            Ok(DeviceEvent::KeyPressTimes(false))
        ));
        assert!(matches!(rx.try_recv(), Ok(DeviceEvent::Connected(..))));
    }

    /// Issue #2: a KeyPressBatch arrives as pad-timed presses, with anything
    /// that is not key 1, 2 or 3 (Hall Effect V3) left out
    #[test]
    fn key_press_batches_become_pad_presses() {
        let (tx, mut rx) = tokio::sync::broadcast::channel(8);
        let press = |key, t_us| proto::KeyPress { key, t_us };
        let msg = proto::DeviceToHost {
            sequence_number: 2,
            payload: Some(proto::device_to_host::Payload::KeyPresses(
                proto::KeyPressBatch {
                    now_us: 5_000,
                    presses: vec![
                        press(1, 1_000),
                        press(4, 1_200),
                        press(3, 1_500),
                        press(2, 2_000),
                    ],
                    dropped: 1,
                },
            )),
        };
        handle_device_message(&msg, &tx);
        match rx.try_recv() {
            Ok(DeviceEvent::KeyPresses {
                now_us,
                presses,
                dropped,
                ..
            }) => {
                assert_eq!(now_us, 5_000);
                assert_eq!(presses, vec![(1, 1_000), (3, 1_500), (2, 2_000)]);
                assert_eq!(dropped, 1);
            }
            other => panic!("{other:?}"),
        }
    }

    /// Firmware that predates §W3-2 sends no owner at all. The event must still
    /// be emitted, carrying nothing, so the previous pad's owner can never be
    /// left standing for this one to be judged against.
    #[test]
    fn a_hello_ack_with_no_owner_still_reports_ownership() {
        let (tx, mut rx) = tokio::sync::broadcast::channel(8);
        let msg = proto::DeviceToHost {
            sequence_number: 1,
            payload: Some(proto::device_to_host::Payload::HelloAck(proto::HelloAck {
                protocol_version: 1,
                device_id: "OPAD-OLD".to_string(),
                ..Default::default()
            })),
        };
        handle_device_message(&msg, &tx);
        assert!(
            matches!(rx.try_recv(), Ok(DeviceEvent::Ownership { owner_id }) if owner_id.is_empty())
        );
    }

    /// F5-08: a pad that answers ClaimOwnership says whether the owner stuck.
    /// Every Hello asks for the answer; firmware predating it never sends one.
    #[test]
    fn a_claim_ownership_ack_reports_whether_the_owner_stuck() {
        match hello_message().payload {
            Some(host_to_device::Payload::Hello(hello)) => assert!(hello.claim_ownership_ack),
            _ => panic!("not a Hello"),
        }
        let (tx, mut rx) = tokio::sync::broadcast::channel(8);
        let msg = proto::DeviceToHost {
            sequence_number: 9,
            payload: Some(proto::device_to_host::Payload::ClaimOwnershipAck(
                proto::ClaimOwnershipAck {
                    success: false,
                    message: "Could not save the owner".to_string(),
                },
            )),
        };
        handle_device_message(&msg, &tx);
        assert!(matches!(
            rx.try_recv(),
            Ok(DeviceEvent::ClaimOwnershipAck { seq: 9, success: false, message })
                if message == "Could not save the owner"
        ));
    }

    fn usb(vid: u16, pid: u16, product: Option<&str>, serial: Option<&str>) -> SerialPortType {
        SerialPortType::UsbPort(serialport::UsbPortInfo {
            vid,
            pid,
            serial_number: serial.map(str::to_string),
            manufacturer: None,
            product: product.map(str::to_string),
        })
    }

    #[test]
    fn tier_one_needs_an_opad_vid_and_an_opad_string() {
        let by_product = usb(0x303A, 0x8415, Some("OPad ESP32-S3"), None);
        assert_eq!(classify_port("/dev/ttyACM0", &by_product), PortClass::Opad);
        let by_serial = usb(0x303A, 0x4001, None, Some("OPAD-A1B2C3D4E5F6"));
        assert_eq!(classify_port("COM7", &by_serial), PortClass::Opad);
        // pid.codes: no OPad firmware has ever used it
        let pidcodes = usb(0x1209, 0x1234, Some("OPad"), Some("OPAD-A1B2C3D4E5F6"));
        assert_eq!(classify_port("COM8", &pidcodes), PortClass::Skip);
        // Another Espressif board that names itself
        let other = usb(0x303A, 0x8415, Some("TinyUSB CDC"), Some("123456"));
        assert_eq!(classify_port("/dev/ttyACM1", &other), PortClass::Skip);
        // Right strings, foreign VID
        let foreign = usb(0x2341, 0x0043, Some("OPad"), None);
        assert_eq!(classify_port("/dev/ttyACM2", &foreign), PortClass::Skip);
        // D1-04: another maker's port with no strings is not even probed
        let ch340 = usb(0x1A86, 0x7523, None, None);
        assert_eq!(classify_port("COM7", &ch340), PortClass::Skip);
    }

    #[test]
    fn ports_without_strings_are_probed_and_system_ports_never() {
        let bare = usb(0x303A, 0x8415, None, None);
        assert_eq!(
            classify_port("COM5", &bare),
            PortClass::Probe { known_vid: true }
        );
        assert_eq!(
            classify_port("/dev/ttyUSB0", &SerialPortType::Unknown),
            PortClass::Probe { known_vid: false }
        );
        for name in ["COM1", "com2", "/dev/ttyS0", "/dev/ttyS12"] {
            assert_eq!(
                classify_port(name, &SerialPortType::Unknown),
                PortClass::Skip
            );
        }
        // The ROM bootloader is never opened by discovery
        let rom = usb(0x303A, 0x1001, None, None);
        assert_eq!(classify_port("/dev/ttyACM0", &rom), PortClass::Skip);
    }

    #[test]
    fn unknown_ports_are_probed_once_known_vid_ports_again_later() {
        let mut h = ProbeHistory::default();
        assert!(h.due("COM9", false));
        h.last_probe.insert("COM9".into(), Instant::now());
        assert!(!h.due("COM9", false));
        // checked_sub: a backdated Instant can underflow soon after boot
        if let Some(then) = Instant::now().checked_sub(PROBE_RETRY_KNOWN_VID) {
            h.last_probe.insert("COM5".into(), then);
            assert!(h.due("COM5", true));
        }
    }

    #[test]
    fn unanswered_hellos_alternate_marked_and_legacy_framing() {
        let seq: Vec<_> = (0..4).map(super::hello_framing).collect();
        assert_eq!(
            seq,
            [
                Framing::Marked,
                Framing::Legacy,
                Framing::Marked,
                Framing::Legacy
            ]
        );
    }

    /// DD#9: the handshake alternates marked / legacy on the 400 ms cadence
    /// while the framing is unknown
    #[test]
    fn handshake_alternates_framings_on_the_retry_cadence() {
        let t0 = Instant::now();
        let ms = |n| t0 + Duration::from_millis(n);
        let mut h = Handshake::default();
        assert_eq!(h.step(t0, false, false), HelloStep::Send(Framing::Marked));
        assert_eq!(h.step(ms(399), false, false), HelloStep::Wait);
        assert_eq!(
            h.step(ms(400), false, false),
            HelloStep::Send(Framing::Legacy)
        );
        assert_eq!(h.step(ms(799), false, false), HelloStep::Wait);
        assert_eq!(
            h.step(ms(800), false, false),
            HelloStep::Send(Framing::Marked)
        );
        assert_eq!(h.unanswered, 3);
    }

    /// Once answered no Hello is due; a re-Hello repeats the learned framing
    /// and a later answer in another framing does not change it
    #[test]
    fn handshake_keeps_the_framing_it_learned() {
        let t0 = Instant::now();
        let mut h = Handshake::default();
        assert_eq!(h.step(t0, true, false), HelloStep::Send(Framing::Marked));
        assert!(h.answered_in(Framing::Legacy));
        assert_eq!(h.unanswered, 0);
        assert_eq!(
            h.step(t0 + Duration::from_secs(10), true, false),
            HelloStep::Wait
        );
        h.restart();
        assert_eq!(h.step(t0, true, false), HelloStep::Send(Framing::Legacy));
        assert_eq!(
            h.step(t0 + HELLO_RETRY, true, false),
            HelloStep::Send(Framing::Legacy)
        );
        assert!(!h.answered_in(Framing::Marked));
        assert_eq!(h.framing, Some(Framing::Legacy));
    }

    /// O9 through the handshake: frames flow across a re-Hello, and unanswered
    /// Hellos reopen then drop whether or not the framing is known
    #[test]
    fn handshake_keeps_the_o9_rules() {
        let mut h = Handshake::default();
        assert!(!h.accepts_frames(false));
        h.answered_in(Framing::Marked);
        h.restart();
        assert!(h.accepts_frames(true), "connected pad mid-re-Hello");

        for known in [None, Some(Framing::Legacy)] {
            let t0 = Instant::now();
            let mut h = Handshake {
                framing: known,
                ..Default::default()
            };
            for i in 0..HELLOS_BEFORE_REOPEN {
                let at = t0 + HELLO_RETRY * i;
                assert!(matches!(h.step(at, true, false), HelloStep::Send(_)));
            }
            let at = t0 + HELLO_RETRY * HELLOS_BEFORE_REOPEN;
            assert_eq!(h.step(at, true, false), HelloStep::ReopenHeld);
            assert_eq!(h.step(at, true, true), HelloStep::Drop);
            assert_eq!(h.step(at, false, false), HelloStep::Drop);
        }
    }

    /// The probe sends one Hello per framing and gives each a full retry
    /// period: a legacy-only pad gets 400 ms to answer on cold plug
    #[test]
    fn the_probe_gives_each_framing_a_full_retry_period() {
        let framings: Vec<_> = (0..PROBE_HELLOS).map(super::hello_framing).collect();
        assert_eq!(framings, [Framing::Marked, Framing::Legacy]);
        const { assert!(PROBE_HELLOS < HELLOS_BEFORE_REOPEN) };

        // Drive it the way probe_handshake does, on a fake clock
        let t0 = Instant::now();
        let mut h = Handshake::default();
        let mut sent = Vec::new();
        let mut gave_up_at = None;
        for tick in 0..=100u32 {
            let now = t0 + Duration::from_millis(u64::from(tick) * 10);
            if h.retry_due(now) && probe_exhausted(h.unanswered) {
                gave_up_at = Some(now - t0);
                break;
            }
            if let HelloStep::Send(f) = h.step(now, false, false) {
                sent.push((now - t0, f));
            }
        }
        assert_eq!(
            sent,
            [
                (Duration::ZERO, Framing::Marked),
                (HELLO_RETRY, Framing::Legacy)
            ]
        );
        assert_eq!(gave_up_at, Some(HELLO_RETRY * PROBE_HELLOS));
    }

    /// Checked frames go out only once the pad agreed, and only on the marked
    /// framing: new app with old firmware stays on marked frames
    #[test]
    fn commands_are_checked_only_after_the_pad_agreed() {
        let mut h = Handshake::default();
        assert_eq!(h.send_framing(), None);
        h.answered_in(Framing::Marked);
        assert_eq!(h.send_framing(), Some(Framing::Marked)); // old firmware: no frame_crc
        h.crc = true;
        assert_eq!(h.send_framing(), Some(Framing::Checked));
        let mut legacy = Handshake::default();
        legacy.answered_in(Framing::Legacy);
        legacy.crc = true;
        assert_eq!(legacy.send_framing(), Some(Framing::Legacy));
        // A checked HelloAck teaches the marked framing
        let mut c = Handshake::default();
        c.answered_in(Framing::Checked);
        assert_eq!(c.framing, Some(Framing::Marked));
        // Every Hello offers it; firmware predating the field ignores it
        match hello_message().payload {
            Some(host_to_device::Payload::Hello(hello)) => assert!(hello.frame_crc),
            _ => panic!("not a Hello"),
        }
    }

    #[test]
    fn device_ids_are_recognised_by_prefix() {
        assert!(is_opad_device_id("OPAD-0011223344AA"));
        // Firmware up to 1.0.0-rc
        assert!(is_opad_device_id("OSUPAD-0011223344AA"));
        assert!(!is_opad_device_id("opad-0011"));
        assert!(!is_opad_device_id(""));
    }

    /// New app, old firmware: a pad that still says OSUPAD- is the same pad,
    /// kept under OPAD-, so its counters, ownership and backups follow it
    #[test]
    fn an_older_pads_device_id_is_kept_as_opad() {
        assert_eq!(
            canonical_device_id("OSUPAD-3CDC75701678"),
            "OPAD-3CDC75701678"
        );
        assert_eq!(
            canonical_device_id("OPAD-3CDC75701678"),
            "OPAD-3CDC75701678"
        );
        let (tx, mut rx) = tokio::sync::broadcast::channel(8);
        let msg = proto::DeviceToHost {
            sequence_number: 1,
            payload: Some(proto::device_to_host::Payload::HelloAck(proto::HelloAck {
                protocol_version: 1,
                device_id: "OSUPAD-3CDC75701678".to_string(),
                ..Default::default()
            })),
        };
        handle_device_message(&msg, &tx);
        let _ownership = rx.try_recv();
        assert!(
            matches!(rx.try_recv(), Ok(DeviceEvent::Counters(c)) if c.device_id == "OPAD-3CDC75701678")
        );
        assert_eq!(
            pad_mac(Some("OSUPAD-3CDC75701678"), None).as_deref(),
            pad_mac(Some("OPAD-3CDC75701678"), None).as_deref()
        );
    }

    fn boot(name: &str, mac: Option<&str>, path: Option<&str>) -> BootloaderPort {
        BootloaderPort {
            name: name.into(),
            location: PadLocation {
                mac: mac.map(Into::into),
                usb_path: path.map(Into::into),
            },
        }
    }

    #[test]
    fn the_bootloader_port_is_matched_by_mac_or_usb_path() {
        let pad = PadLocation {
            mac: Some("3CDC75701678".into()),
            usb_path: Some("1-3".into()),
        };
        let other = boot("/dev/ttyACM1", Some("AABBCCDDEEFF"), Some("1-4"));
        let ours = boot("/dev/ttyACM2", Some("3CDC75701678"), Some("1-3"));
        // Even though the other board was there first and is listed first
        let all = [other.clone(), ours.clone()];
        let pre = ["/dev/ttyACM1".to_string()];
        assert_eq!(
            select_bootloader_port(&all, &pad, &pre),
            BootloaderMatch::Found("/dev/ttyACM2".into())
        );
        // Only the stranger is in download mode: never it
        assert_eq!(
            select_bootloader_port(&[other], &pad, &[]),
            BootloaderMatch::None
        );
        // USB path alone is enough (no serial string reported)
        let by_path = boot("/dev/ttyACM3", None, Some("1-3"));
        assert_eq!(
            select_bootloader_port(&[by_path], &pad, &[]),
            BootloaderMatch::Found("/dev/ttyACM3".into())
        );
    }

    #[test]
    fn unidentifiable_bootloader_ports_need_to_be_the_only_new_one() {
        let pad = PadLocation::default();
        let a = boot("COM4", None, None);
        let b = boot("COM6", None, None);
        assert_eq!(
            select_bootloader_port(&[a.clone(), b.clone()], &pad, &["COM4".into()]),
            BootloaderMatch::Found("COM6".into())
        );
        assert_eq!(
            select_bootloader_port(&[a, b], &pad, &[]),
            BootloaderMatch::Ambiguous(vec!["COM4".into(), "COM6".into()])
        );
    }

    #[test]
    fn macs_are_normalised_from_both_spellings() {
        assert_eq!(
            normalize_mac("3c:dc:75:70:16:78").as_deref(),
            Some("3CDC75701678")
        );
        assert_eq!(
            normalize_mac("3CDC75701678").as_deref(),
            Some("3CDC75701678")
        );
        assert_eq!(normalize_mac("123456"), None);
    }

    #[test]
    fn the_mac_falls_back_to_device_id_when_the_serial_is_not_an_opad_one() {
        let id = Some("OPAD-3CDC75701678");
        // Windows composite-device instance id as the serial
        assert_eq!(
            pad_mac(Some("7&2ABC&0&0000"), id).as_deref(),
            Some("3CDC75701678")
        );
        assert_eq!(
            pad_mac(Some("OPAD-nothex"), id).as_deref(),
            Some("3CDC75701678")
        );
        assert_eq!(pad_mac(None, id).as_deref(), Some("3CDC75701678"));
        // The USB serial still wins when it identifies the pad
        assert_eq!(
            pad_mac(Some("OPAD-AABBCCDDEEFF"), id).as_deref(),
            Some("AABBCCDDEEFF")
        );
        assert_eq!(pad_mac(Some("7&2ABC&0&0000"), None), None);
    }

    #[test]
    fn reported_configs_map_pin_zero_to_the_default_pins() {
        let mut c = proto::ConfigPayload {
            key1_hid_usage: 0x1D,
            key2_hid_usage: 0x1B,
            debounce_us: 5000,
            brightness: 80,
            display_sleep_seconds: 600,
            gameplay_display_hz: 10,
            ..Default::default()
        };
        let cfg = device_config_from(&c);
        assert_eq!(
            (cfg.key1_gpio, cfg.key2_gpio),
            (opad_model::DEFAULT_KEY1_GPIO, opad_model::DEFAULT_KEY2_GPIO)
        );
        assert_eq!(cfg.tosu_endpoint, DeviceConfig::default().tosu_endpoint);
        assert_eq!((cfg.key1_hid_usage, cfg.brightness), (0x1D, 80));

        c.key1_gpio = 4;
        c.key2_gpio = 5;
        let cfg = device_config_from(&c);
        assert_eq!((cfg.key1_gpio, cfg.key2_gpio), (4, 5));

        // Firmware without swipes reports 0: the defaults
        assert_eq!(
            (cfg.swipe_left_action, cfg.swipe_right_action),
            (SwipeAction::PrevTrack, SwipeAction::NextTrack)
        );
        c.swipe_left_action = SwipeAction::Key.to_wire() as i32;
        c.swipe_left_key = 0x3B;
        c.swipe_right_action = SwipeAction::None.to_wire() as i32;
        let cfg = device_config_from(&c);
        assert_eq!(
            (
                cfg.swipe_left_action,
                cfg.swipe_left_key,
                cfg.swipe_right_action
            ),
            (SwipeAction::Key, 0x3B, SwipeAction::None)
        );
        assert_eq!(
            (cfg.swipe_up_action, cfg.swipe_down_action),
            (SwipeAction::VolumeUp, SwipeAction::VolumeDown)
        );
        c.swipe_up_action = SwipeAction::VolumeDown.to_wire() as i32;
        c.swipe_down_action = SwipeAction::Mute.to_wire() as i32;
        let cfg = device_config_from(&c);
        assert_eq!(
            (cfg.swipe_up_action, cfg.swipe_down_action),
            (SwipeAction::VolumeDown, SwipeAction::Mute)
        );
    }

    #[test]
    fn a_setting_from_newer_firmware_is_kept_not_replaced_by_a_default() {
        // The pad reports a swipe action and a rapid trigger mode that this
        // app has no name for
        let mut c = proto::ConfigPayload {
            swipe_up_action: 9,
            swipe_up_key: 0x3A,
            swipe_up_modifiers: 0x01,
            swipe_down_action: SwipeAction::Mute.to_wire() as i32,
            key1_he: Some(proto::HeKeySettings {
                actuation: 500,
                rt_mode: 4,
                ..Default::default()
            }),
            ..Default::default()
        };
        c.key1_hid_usage = 0x1D;
        let cfg = device_config_from(&c);
        assert_eq!(cfg.swipe_up_action, SwipeAction::Unknown(9));
        assert_eq!(
            cfg.key1_he.unwrap().rt_mode,
            opad_model::HeRtMode::Unknown(4)
        );

        // Saving anything sends them back as "keep current", with the key
        // and modifiers the pad reported, and the rest as it is
        let sent = crate::config_payload(&cfg);
        assert_eq!(sent.swipe_up_action, 0);
        assert_eq!((sent.swipe_up_key, sent.swipe_up_modifiers), (0x3A, 0x01));
        assert_eq!(sent.key1_he.unwrap().rt_mode, 0);
        assert_eq!(sent.swipe_down_action, SwipeAction::Mute.to_wire() as i32);

        // Until the person picks something else for it
        let mut changed = cfg.clone();
        changed.swipe_up_action = SwipeAction::VolumeUp;
        assert_eq!(
            crate::config_payload(&changed).swipe_up_action,
            SwipeAction::VolumeUp.to_wire() as i32
        );
    }

    #[test]
    fn test_bottom_dead_zone_zero_can_be_set_and_decoded() {
        let mut c = proto::ConfigPayload {
            key1_he: Some(proto::HeKeySettings {
                actuation: 500,
                release_hyst: 100,
                top_reset: 100,
                rt_press: 150,
                rt_release: 150,
                bottom_dead_zone: Some(0),
                rt_mode: 1,
                allow_below_noise_floor: None,
            }),
            ..Default::default()
        };
        let cfg = device_config_from(&c);
        let k1 = cfg.key1_he.expect("key1_he present");
        assert_eq!(k1.bottom_dead_zone, 0);

        // When bottom_dead_zone is None, defaults to 0
        c.key1_he = Some(proto::HeKeySettings {
            actuation: 500,
            release_hyst: 100,
            top_reset: 100,
            rt_press: 150,
            rt_release: 150,
            bottom_dead_zone: None,
            rt_mode: 1,
            allow_below_noise_floor: None,
        });
        let cfg = device_config_from(&c);
        assert_eq!(cfg.key1_he.unwrap().bottom_dead_zone, 0);

        // Explicit non-zero also round-trips
        c.key1_he = Some(proto::HeKeySettings {
            actuation: 500,
            release_hyst: 100,
            top_reset: 100,
            rt_press: 150,
            rt_release: 150,
            bottom_dead_zone: Some(150),
            rt_mode: 1,
            allow_below_noise_floor: None,
        });
        let cfg = device_config_from(&c);
        assert_eq!(cfg.key1_he.unwrap().bottom_dead_zone, 150);

        // Protobuf wire round-trip with prost
        use opad_protocol::prost::Message;
        let original = proto::HeKeySettings {
            actuation: 500,
            release_hyst: 100,
            top_reset: 100,
            rt_press: 150,
            rt_release: 150,
            bottom_dead_zone: Some(0),
            rt_mode: 1,
            allow_below_noise_floor: None,
        };
        let mut buf = Vec::new();
        original.encode(&mut buf).unwrap();
        let decoded = proto::HeKeySettings::decode(&buf[..]).unwrap();
        assert_eq!(decoded.bottom_dead_zone, Some(0));
    }

    /// What a pad reports comes back unchanged when the app saves it: every
    /// field set to something other than its default, including a swipe
    /// action and a rapid trigger mode this app does not know (those go back
    /// as 0, "keep current")
    #[test]
    fn pad_config_survives_read_then_write() {
        let he = |n: u32, rt_mode: i32| proto::HeKeySettings {
            actuation: 400 + n,
            release_hyst: 50 + n,
            top_reset: 60 + n,
            rt_press: 70 + n,
            rt_release: 80 + n,
            bottom_dead_zone: Some(5 + n),
            rt_mode,
            allow_below_noise_floor: Some(true),
        };
        let reported = proto::ConfigPayload {
            key1_hid_usage: 0x04,
            key2_hid_usage: 0x05,
            debounce_us: 1500,
            brightness: 40,
            display_sleep_seconds: 30,
            gameplay_display_hz: 20,
            #[allow(deprecated)]
            press_color_rgb: 0,
            key1_gpio: 2,
            key2_gpio: 4,
            swipe_left_action: SwipeAction::Key.stored() as i32,
            swipe_right_action: SwipeAction::Mute.stored() as i32,
            swipe_left_key: 0x3A,
            swipe_right_key: 0x3B,
            swipe_up_action: 99,
            swipe_down_action: SwipeAction::PlayPause.stored() as i32,
            swipe_up_key: 0x3C,
            swipe_down_key: 0x3D,
            swipe_up_modifiers: 0x01,
            swipe_down_modifiers: 0x02,
            swipe_left_modifiers: 0x04,
            swipe_right_modifiers: 0x08,
            key1_he: Some(he(1, proto::HeRtMode::Normal as i32)),
            key2_he: Some(he(2, proto::HeRtMode::Continuous as i32)),
            key3_hid_usage: Some(0x07),
            key3_he: Some(he(3, 42)),
            game_keys: Some(0b101),
        };
        let written = crate::config_payload(&device_config_from(&reported));
        let expected = proto::ConfigPayload {
            swipe_up_action: 0,
            key3_he: Some(he(3, 0)),
            ..reported
        };
        assert_eq!(written, expected);
    }

    /// The model's wire numbers are opad.proto's
    #[test]
    fn model_enums_match_the_proto() {
        use opad_model::{HeCalError as E, HeCalStage as S, HeRtMode as R};
        use proto::{HeCalError as PE, HeCalStage as PS, HeRtMode as PR, SwipeAction as PA};
        for (model, wire) in [
            (SwipeAction::None, PA::None),
            (SwipeAction::PrevTrack, PA::PrevTrack),
            (SwipeAction::NextTrack, PA::NextTrack),
            (SwipeAction::PlayPause, PA::PlayPause),
            (SwipeAction::Mute, PA::Mute),
            (SwipeAction::Key, PA::Key),
            (SwipeAction::VolumeUp, PA::VolumeUp),
            (SwipeAction::VolumeDown, PA::VolumeDown),
        ] {
            assert_eq!(model.to_wire(), wire as u32, "{model:?}");
            assert_eq!(SwipeAction::from_wire(wire as u32), Some(model));
        }
        for (model, wire) in [
            (R::Off, PR::Off),
            (R::Normal, PR::Normal),
            (R::Continuous, PR::Continuous),
        ] {
            assert_eq!(model.to_wire(), wire as u32, "{model:?}");
        }
        for (model, wire) in [
            (S::None, PS::None),
            (S::Rest, PS::Rest),
            (S::Key1, PS::Key1),
            (S::Key2, PS::Key2),
            (S::Success, PS::Success),
            (S::Failed, PS::Failed),
            (S::Key3, PS::Key3),
        ] {
            assert_eq!(S::from_wire(wire as u32), model, "{wire:?}");
        }
        for (model, wire) in [
            (E::None, PE::None),
            (E::RestNotStill, PE::RestNotStill),
            (E::RestOutOfRange, PE::RestOutOfRange),
            (E::RestPressed, PE::RestPressed),
            (E::SignalNotRising, PE::SignalNotRising),
            (E::SpanTooSmall, PE::SpanTooSmall),
            (E::PeaksInconsistent, PE::PeaksInconsistent),
            (E::TooFewPeaks, PE::TooFewPeaks),
            (E::TooManyPeaks, PE::TooManyPeaks),
            (E::Timeout, PE::Timeout),
        ] {
            assert_eq!(E::from_wire(wire as u32), model, "{wire:?}");
        }
    }

    #[test]
    fn test_fit_nanopb_string() {
        assert_eq!(fit_nanopb_string("Lunatic", 32), "Lunatic");
        assert_eq!(fit_nanopb_string(&"a".repeat(100), 64).len(), 63);
        // Never splits a multi-byte UTF-8 character
        let jp = "灰".repeat(30); // 3 bytes each
        let fitted = fit_nanopb_string(&jp, 64);
        assert!(fitted.len() <= 63 && fitted.chars().all(|c| c == '灰'));
    }
}

#[cfg(test)]
mod write_tests {
    use super::{after_write_failure, track_partial, write_frame, WriteRecovery, WRITE_DEADLINE};
    use std::io::Write;
    use std::time::{Duration, Instant};

    /// A port that times out a few times, then takes 3 bytes per write
    struct BusyPort {
        timeouts: u32,
        written: Vec<u8>,
    }

    impl Write for BusyPort {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            if self.timeouts > 0 {
                self.timeouts -= 1;
                return Err(std::io::ErrorKind::TimedOut.into());
            }
            let n = buf.len().min(3);
            self.written.extend_from_slice(&buf[..n]);
            Ok(n)
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn a_busy_pad_delays_a_frame_but_gets_all_of_it() {
        let mut port = BusyPort {
            timeouts: 5,
            written: Vec::new(),
        };
        write_frame(&mut port, b"0123456789", WRITE_DEADLINE).unwrap();
        assert_eq!(port.written, b"0123456789");

        // A pad that never takes it fails once the deadline passes
        let mut stuck = BusyPort {
            timeouts: u32::MAX,
            written: Vec::new(),
        };
        let err = write_frame(&mut stuck, b"x", Duration::from_millis(30)).unwrap_err();
        assert_eq!(err.error.kind(), std::io::ErrorKind::TimedOut);
        assert!(
            !err.partial,
            "nothing went out: the frame boundary is intact"
        );
    }

    /// A port that takes 3 bytes, then times out forever
    struct StallsMidFrame {
        took: bool,
        written: Vec<u8>,
    }

    impl Write for StallsMidFrame {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            if self.took {
                return Err(std::io::ErrorKind::TimedOut.into());
            }
            self.took = true;
            let n = buf.len().min(3);
            self.written.extend_from_slice(&buf[..n]);
            Ok(n)
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn a_frame_cut_short_is_reported_as_partial() {
        let mut port = StallsMidFrame {
            took: false,
            written: Vec::new(),
        };
        let err = write_frame(&mut port, b"0123456789", Duration::from_millis(30)).unwrap_err();
        assert!(err.partial);
        assert_eq!(port.written, b"012");
    }

    /// Half a frame on the wire would swallow the next ones on the pad: the
    /// port is reopened (DTR drop resets the pad's parser) before anything
    /// else is written (D1-01)
    #[test]
    fn a_partial_write_reopens_the_port() {
        // A connected pad keeps being reported as connected across the reopen
        assert_eq!(
            after_write_failure(true, true, false),
            WriteRecovery::ReopenHeld
        );
        // Not handshaken yet, or already reopened once and still failing
        assert_eq!(
            after_write_failure(true, false, false),
            WriteRecovery::Reopen
        );
        assert_eq!(after_write_failure(true, true, true), WriteRecovery::Reopen);
        // Nothing went out: the stream is still in step, keep the port
        assert_eq!(after_write_failure(false, true, false), WriteRecovery::Keep);
    }

    /// The stale-partial timer starts again whenever a frame is consumed, so
    /// a steady stream of frames split across reads is never dropped (D1-03)
    #[test]
    fn the_partial_timer_restarts_when_a_frame_is_consumed() {
        let t0 = Instant::now();
        let t1 = t0 + Duration::from_millis(300);
        // Bytes left over after an empty buffer: a new partial
        assert_eq!(track_partial(None, 0, 10, 10, t0), Some(t0));
        // More bytes of the same frame: it keeps its start
        assert_eq!(track_partial(Some(t0), 10, 5, 15, t1), Some(t0));
        // A frame was consumed and bytes of the next are left: new start
        assert_eq!(track_partial(Some(t0), 15, 20, 7, t1), Some(t1));
        // Nothing left: no partial
        assert_eq!(track_partial(Some(t0), 15, 20, 0, t1), None);
    }
}

fn he_live_sample_from(s: &proto::HeLiveSample) -> opad_model::HeLiveSample {
    opad_model::HeLiveSample {
        key1_raw: s.key1_raw,
        key2_raw: s.key2_raw,
        key3_raw: s.key3_raw,
        key1_down: s.key1_down,
        key2_down: s.key2_down,
        key3_down: s.key3_down,
    }
}
