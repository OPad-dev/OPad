use parking_lot::Mutex;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::{Duration, Instant};

use opad_ipc::TapStatsSnapshot;
use opad_layout::{Layout, Screen};
use opad_model::result_anim::{self, Trigger};
use opad_model::tap_rate::{
    self, AttemptStats, AttemptTracker, BeatmapRef, SongClock, TapHistory, DEFAULT_HISTORY_DAYS,
};
use opad_model::ui_source::SourceValue;
use opad_model::{
    CounterSource, CounterState, DeviceConfig, DeviceInfo, IncompatibleDevice, KeyCounts,
    LatencyStats, LogLevel, RuntimeMode,
};
use opad_protocol::proto;

use crate::telemetry::DataSync;
use tracing::{info, warn};

pub const COOLDOWN_DURATION: Duration = Duration::from_secs(5);
pub const HOST_STATUS_INTERVAL: Duration = Duration::from_secs(1);
pub const STATUS_POLL_INTERVAL: Duration = Duration::from_secs(1);
pub const RETRY_REWIND_MS: f64 = 2000.0;
/// How long after a play session has settled the automatic backup is written.
///
/// A backup is a storage write, so P1-3 forbids it during PLAYING and
/// COOLDOWN; this delay is measured from IDLE, not from the end of the map,
/// and the write re-checks IDLE when it fires. It is also long enough that
/// starting the next map immediately cancels the write instead of racing it.
/// Do not shorten it — the delay *is* the mechanism.
pub const AUTO_BACKUP_DELAY: Duration = Duration::from_secs(20);
/// How often the tap rate history is re-read in IDLE, so a "last 30 days"
/// window keeps sliding while the app just sits there
pub const TAP_HISTORY_REFRESH: Duration = Duration::from_secs(3600);
/// Ended attempts kept in memory while they cannot be saved (storage down).
/// The oldest are dropped past this; each is a few hundred bytes.
pub const MAX_UNSAVED_ATTEMPTS: usize = 500;

/// Where an attempt's key-downs come from. The pad's own timestamps are exact
/// (µs, taken where the press is accepted); tosu's are when its message
/// arrived, which bunches up when tosu is busy, so they are only used for a
/// pad that does not time its presses (older firmware), and with peaks over
/// at least COARSE_PEAK_MIN_SPAN_MS.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PressSource {
    /// No press yet: the first source to deliver one decides
    Undecided,
    Pad,
    Tosu,
}

/// tosu presses seen before a pad that times its own sends any, after which
/// the attempt is not the pad's (a replay, or another keyboard): shown from
/// tosu and not saved
const TOSU_ONLY_PRESSES: u32 = 8;

/// The tap rate statistics the daemon holds (issue #2)
#[derive(Clone, Debug, Default)]
pub struct TapState {
    /// What `GetTapStats` answers
    pub snapshot: TapStatsSnapshot,
    /// `snapshot.period_days` was changed while storage writes were blocked
    /// and still has to be saved
    pub period_unsaved: bool,
}

#[derive(Clone, Debug)]
pub struct DaemonState {
    pub mode: RuntimeMode,
    pub device_connected: bool,
    pub device_info: Option<DeviceInfo>,
    pub counters: CounterState,
    pub counters_source: CounterSource,
    pub pc_counters: Option<CounterState>,
    pub esp_counters: Option<CounterState>,
    pub config: DeviceConfig,
    pub last_sync_time: Option<String>,
    pub last_sync_error: Option<String>,
    pub storage_error: Option<String>,
    pub tosu_connected: bool,
    /// osu! should get the pad's volume swipes: in front on Windows, running
    /// (osu!lazer) on Linux. See `osu_window`.
    pub osu_active: bool,
    pub latency: Option<LatencyStats>,
    pub pending_replacement: Option<String>,
    /// This install's identity (§W3-1). `None` when storage is unavailable, in
    /// which case ownership is neither claimed nor checked. Lives here rather
    /// than on the controller so the IPC handler resolving a takeover can
    /// reach it without a second copy to keep in step.
    pub install_id: Option<String>,
    /// Set when the connected pad says a different install owns it (§W3-3).
    /// Counter sync is blocked until the user answers.
    pub pending_takeover: Option<PendingTakeover>,
    /// This pad belongs to another installation and we are leaving it alone —
    /// while the prompt is open, and afterwards if the user said so. Nothing
    /// is pushed to it and nothing is synced from it. It keeps working as a
    /// keyboard throughout, which was never in question (§A.6.1).
    pub foreign_pad: bool,
    pub incompatible: Option<IncompatibleDevice>,
    pub ui_values: Vec<(u8, SourceValue)>,
    pub custom_layouts: HashMap<Screen, Layout>,
    /// When the last automatic counter backup was written, RFC 3339. Seeded
    /// at startup from the backup directory, so a restart does not read as
    /// "never".
    pub last_backup: Option<String>,
    /// The connected pad is one we know but came back blank (NVS erased:
    /// generation 1, zero counters, or DIAG_EVENT_NVS_ERASED). The next sync
    /// restores its counters from this PC; its default config is not adopted.
    pub nvs_restore_pending: bool,
    pub tap: TapState,
    pub he_calibration: Option<opad_model::HeCalibrationStatus>,
    pub latest_he_progress: Option<opad_model::HeCalibrationProgress>,
    /// Key 3's counters, while a pad with three keys is connected
    pub key3: Option<opad_model::Key3Counters>,
    /// When the pad was last used, for the automatic firmware update
    pub pad_activity: PadActivity,
    /// Who has taken the pad's serial port from the device loop for a flash.
    /// One holder at a time: a second flash, or an app install that would
    /// restart OPad, waits or is refused while this is set.
    pub flash: Option<FlashHolder>,
}

/// See [`DaemonState::flash`]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FlashHolder {
    /// `opadctl flash` or `opadctl bootloader`, from PrepareFlash until it
    /// hands the port back or its connection drops
    Client,
    /// The daemon's own firmware update, from its counter sync until the pad
    /// has come back
    FirmwareUpdate,
}

impl FlashHolder {
    /// Why something else cannot have the pad now, as shown to a person
    pub fn busy_reason(self) -> &'static str {
        match self {
            FlashHolder::Client => "The pad is already being flashed by opadctl",
            FlashHolder::FirmwareUpdate => "The pad's firmware is being updated right now",
        }
    }
}

/// When the pad was last used: a key press (its counters go up), or its screen
/// waking (a key or a touch). The daemon sees no other touches, so a screen
/// that has gone to sleep is the evidence that nobody has touched it since.
#[derive(Clone, Debug, Default)]
pub struct PadActivity {
    /// The last key press or screen wake, or when the pad connected
    pub last: Option<std::time::Instant>,
    /// The pad's screen is asleep: from its status, then its sleep and wake
    /// log events
    pub display_asleep: bool,
}

impl PadActivity {
    pub fn used_now(&mut self) {
        self.last = Some(std::time::Instant::now());
    }

    /// How long the pad has gone unused, if it is known
    pub fn idle_for(&self) -> Option<std::time::Duration> {
        self.last.map(|t| t.elapsed())
    }
}

impl DaemonState {
    /// Why nothing may be pushed to or synced from the connected pad right now,
    /// or `None` when it may. Every sync trigger and every IPC handler that
    /// writes counters, config or layouts to the pad asks this one question, so
    /// a pad owned by another install (§W3-3), or one waiting on the user's
    /// replacement answer, is never written behind the prompt's back.
    pub fn pad_guard(&self) -> Option<&'static str> {
        if self.foreign_pad || self.pending_takeover.is_some() {
            Some("Pad belongs to another install; resolve the takeover prompt first")
        } else if self.pending_replacement.is_some() {
            Some("A replacement pad is waiting on your answer; resolve that prompt first")
        } else {
            None
        }
    }

    pub fn may_touch_pad(&self) -> bool {
        self.pad_guard().is_none()
    }
}

use opad_model::diag::DIAG_EVENT_NVS_ERASED;

/// The four cases in the §W3-3 table
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Ownership {
    /// This install has no identity, so it claims nothing and prompts about
    /// nothing (§W3-1, degraded storage)
    NoIdentity,
    /// All-zero or absent: claim it silently
    Unclaimed,
    Ours,
    /// A different install: prompt, and block counter sync until answered
    Someone,
}

/// A pad that belongs to another installation, waiting on the user (§W3-3)
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PendingTakeover {
    pub device_id: String,
    /// The pad's lifetime counters, which the prompt shows so the choice
    /// between keeping them and keeping this PC's is an informed one
    pub device_key1: u64,
    pub device_key2: u64,
}

/// A ResetCounters that has not reached the pad yet. The next successful
/// sync with that pad pushes zeroed counters with `force_restore`, so the
/// counters the pad reports on connect cannot undo the reset.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PendingCounterReset {
    /// The pad the reset was made for. `None` when no pad was known yet: it
    /// then applies to the first pad synced.
    pub device_id: Option<String>,
}

impl PendingCounterReset {
    pub fn applies_to(&self, device_id: &str) -> bool {
        self.device_id.as_deref().is_none_or(|id| id == device_id)
    }
}

#[derive(Default, Clone, Debug)]
pub struct PendingOperations {
    pub pending_config: Option<DeviceConfig>,
    pub pending_layouts: Vec<(Screen, Option<Layout>)>,
    pub pending_device_push: Option<PendingCounterReset>,
    pub pending_last_seen: Option<String>,
    /// A pad's own config adopted on connect while writes were blocked: saved
    /// by the next sync, not sent back to the pad (D2-11)
    pub pending_saved_config: Option<DeviceConfig>,
}

#[derive(Debug, Clone)]
pub enum RuntimeEvent {
    DeviceConnected(DeviceInfo, Option<DeviceConfig>),
    /// The pad's recorded owner, from the same HelloAck as the connect (§W3-3)
    DeviceOwnership(Vec<u8>),
    DeviceDisconnected,
    DeviceCounters(CounterState),
    DeviceStatus {
        latency: LatencyStats,
        he_calibration: Option<opad_model::HeCalibrationStatus>,
        key3: opad_model::Key3Counters,
        /// The pad's screen is asleep (`DeviceStatus.display_asleep`)
        display_asleep: bool,
    },
    DeviceHeCalibrationProgress(opad_model::HeCalibrationProgress),
    DeviceLogBatch(proto::LogEventBatch),
    TosuTelemetry {
        is_playing: bool,
        live_time_ms: f64,
        values: Vec<(u8, SourceValue)>,
        beatmap: BeatmapRef,
        failed: bool,
        clock: Option<SongClock>,
        /// Someone else's play (a replay): not measured
        other_player: bool,
        /// osu! is on the results screen with this rank
        results_grade: Option<String>,
    },
    /// osu!'s K1/K2 key-down counters changed (tosu precise socket)
    TosuKeys(KeyCounts),
    /// Whether the connecting pad times its key-downs itself (HelloAck,
    /// before `DeviceConnected`)
    PadPressTimes(bool),
    /// Key-downs timed on the pad: (key 1 or 2, pad µs), oldest first
    PadPresses {
        now_us: u64,
        presses: Vec<(u8, u64)>,
        dropped: u32,
        received: Instant,
    },
    TosuConnectionChanged(bool),
    /// osu! became active or stopped being active (`osu_window`)
    OsuActiveChanged(bool),
    Tick(Instant),
    /// A background sync finished: the counters both sides now hold and
    /// when (RFC 3339), or why it failed, which leaves the counters as they were
    SyncCompleted(Result<(CounterState, String), String>),
    SqliteReconnected {
        config: Option<DeviceConfig>,
        layouts: Vec<(Screen, Layout)>,
        stored_device: Option<CounterState>,
    },
    SqliteError(String),
}

#[derive(Debug, Clone, PartialEq)]
pub enum RuntimeAction {
    /// The pad names another install as its owner. Take it over without a
    /// prompt if that loses no presses (see [`pc_is_ahead`]); otherwise the
    /// prompt stays up for the user.
    TakeOverIfPadIsAhead,
    SendTimeSync,
    SendConfig(DeviceConfig),
    SaveDeviceConfig(DeviceConfig),
    SendHostStatus {
        tosu_connected: bool,
        is_playing: bool,
        play_id: u32,
        /// Volume swipes go to osu! ([`DaemonState::osu_active`])
        osu_active: bool,
    },
    SendDataUpdate(Vec<(u8, SourceValue)>),
    /// The player's own play reached the results screen (issue #3)
    PlayAnimation {
        animation: u32,
        grade: String,
    },
    SendLayout(Screen, Layout),
    TriggerSync,
    /// Write this install's id into the pad's NVS (§W3-2). Only ever emitted
    /// for an unclaimed pad, or after the user chose to take one over.
    ClaimOwnership,
    RequestDeviceStatus,
    SetStorageWritesAllowed(bool),
    SaveInitialDeviceState(DeviceInfo, CounterState),
    TouchDeviceLastSeen(String),
    PushEspLog {
        level: LogLevel,
        tag: String,
        message: String,
    },
    /// Write a JSON counter backup to `<data>/backups` (§P1-3-safe: only ever
    /// emitted in IDLE, `AUTO_BACKUP_DELAY` after the post-play sync settled).
    WriteAutoBackup,
    /// Save ended attempts' tap rate, and the history period if it changed
    /// during gameplay, then re-read the history. Only ever emitted in IDLE
    /// (P1-3). What cannot be saved goes back through
    /// [`RuntimeController::requeue_tap_attempts`].
    SaveTapStats {
        attempts: Vec<AttemptStats>,
        period_days: Option<u32>,
    },
    /// Re-read the tap rate history for the configured period (a read, so
    /// allowed in any mode)
    RefreshTapHistory,
    /// Launch the GUI on the calibration page (`opad-gui --page calibrate`)
    LaunchGuiCalibration,
}

pub struct RuntimeController {
    /// The state `on_event` works on. When the controller is driven through
    /// [`apply_event`] the live copy is the shared `Arc<Mutex<DaemonState>>`:
    /// it is swapped in here only for the length of one event, and between
    /// events this field holds a spare copy that nothing should read.
    pub state: DaemonState,
    pub pending_ops: PendingOperations,
    pub cooldown_deadline: Option<Instant>,
    /// Armed when a play session's sync settles into IDLE; fires one
    /// `WriteAutoBackup` and disarms. Cleared the moment the mode leaves IDLE,
    /// so a new map cancels the pending write rather than deferring it.
    pub backup_deadline: Option<Instant>,
    /// Set on the COOLDOWN -> SYNC transition and consumed by the matching
    /// `SyncCompleted`, so only a *post-play* sync arms a backup. The periodic
    /// five-minute idle sync must not: it would turn the rotation into a
    /// clock rather than a record of play sessions.
    backup_after_sync: bool,
    pub last_host_status: Instant,
    pub last_status_poll: Instant,
    pub last_periodic_sync: Instant,
    pub last_periodic_time_sync: Instant,
    pub last_synced_counters: Option<CounterState>,
    pub play_id: u32,
    pub last_live_ms: Option<f64>,
    pub data_sync: DataSync,
    pub known_devices: HashSet<String>,
    pub has_initial_db_entry: bool,
    /// The owner the *currently connecting* pad reported. Overwritten by every
    /// HelloAck and cleared on disconnect, so it can never be the last pad's.
    reported_owner: Option<Vec<u8>>,
    /// `state.counters` as they were when the connecting pad's HelloAck began,
    /// so a pad that turns out to be incompatible leaves no trace in them
    pre_hello_counters: Option<CounterState>,
    /// Whether the shared state had a replacement prompt open when
    /// [`apply_event`] last published it, so the next call can tell that IPC
    /// resolved it in between
    replacement_was_pending: bool,
    /// The attempt being played; None outside gameplay and after a fail
    tap_attempt: Option<AttemptTracker>,
    /// The last key counters tosu reported, in any mode, so an attempt's
    /// first press is measured against the count before it
    last_keys: Option<(u32, u32)>,
    /// tosu's fail flag on the previous frame: an attempt ends on the edge
    last_failed: bool,
    /// The map on screen is someone else's play (replay, spectating,
    /// Autoplay): the daemon is Playing, but the pad is not in a map (D8-05)
    watching_other: bool,
    /// Ended attempts waiting for IDLE to be saved
    tap_unsaved: Vec<AttemptStats>,
    /// The history last put into `data_sync`, to notice a new one
    tap_published_history: Option<TapHistory>,
    last_tap_history_refresh: Instant,
    /// The connected pad sends its key-down times (KeyPressBatch)
    pad_press_times: bool,
    /// This host's Instant for the pad's clock zero, the earliest seen: the
    /// batch that arrived quickest. Fixed per connection, so the gaps between
    /// pad presses keep the pad's precision.
    pad_epoch: Option<Instant>,
    press_source: PressSource,
    /// tosu presses held while the source is undecided
    tosu_pending: Vec<(u32, u32, Instant)>,
    /// The player's own play is on (or just left) osu!'s play screen and did
    /// not fail: its results screen gets an animation. Cleared by any other
    /// screen, so results opened from song select, or a replay's, get none.
    results_armed: bool,
    /// The last tosu frame was the results screen: what it plays is decided
    /// once, on its first frame
    on_results_screen: bool,
    /// The pads the app was opened on for calibration this run: a pad that
    /// is plugged in again uncalibrated does not open it again (D2-13)
    cal_gui_launched_for: std::collections::HashSet<String>,
}

impl RuntimeController {
    pub fn new(
        initial_config: DeviceConfig,
        initial_device: Option<DeviceInfo>,
        initial_counters: CounterState,
        initial_layouts: HashMap<Screen, Layout>,
        storage_error: Option<String>,
        existing_device_ids: Vec<String>,
        now: Instant,
    ) -> Self {
        let mut known = HashSet::new();
        for id in &existing_device_ids {
            known.insert(id.clone());
        }
        let has_initial_db_entry = !existing_device_ids.is_empty() || initial_device.is_some();
        if let Some(d) = &initial_device {
            known.insert(d.device_id.clone());
        }

        let state = DaemonState {
            mode: RuntimeMode::Idle,
            device_connected: false,
            device_info: initial_device,
            counters: initial_counters.clone(),
            counters_source: CounterSource::Pc,
            pc_counters: if initial_counters.device_id.is_empty() {
                None
            } else {
                Some(initial_counters.clone())
            },
            esp_counters: None,
            config: initial_config,
            last_sync_time: None,
            last_sync_error: None,
            storage_error,
            tosu_connected: false,
            osu_active: false,
            latency: None,
            pending_replacement: None,
            install_id: None,
            pending_takeover: None,
            foreign_pad: false,
            nvs_restore_pending: false,
            incompatible: None,
            ui_values: Vec::new(),
            custom_layouts: initial_layouts,
            last_backup: None,
            tap: TapState {
                snapshot: TapStatsSnapshot {
                    period_days: DEFAULT_HISTORY_DAYS,
                    ..Default::default()
                },
                period_unsaved: false,
            },
            he_calibration: None,
            latest_he_progress: None,
            key3: None,
            pad_activity: PadActivity::default(),
            flash: None,
        };

        Self {
            state,
            pending_ops: PendingOperations::default(),
            cooldown_deadline: None,
            backup_deadline: None,
            backup_after_sync: false,
            last_host_status: now - HOST_STATUS_INTERVAL,
            last_status_poll: now,
            last_periodic_sync: now,
            last_periodic_time_sync: now,
            last_synced_counters: None,
            play_id: chrono::Utc::now().timestamp() as u32,
            last_live_ms: None,
            data_sync: DataSync::default(),
            known_devices: known,
            has_initial_db_entry,
            reported_owner: None,
            pre_hello_counters: None,
            replacement_was_pending: false,
            tap_attempt: None,
            last_keys: None,
            last_failed: false,
            watching_other: false,
            tap_unsaved: Vec::new(),
            tap_published_history: None,
            last_tap_history_refresh: now,
            pad_press_times: false,
            pad_epoch: None,
            press_source: PressSource::Undecided,
            tosu_pending: Vec::new(),
            results_armed: false,
            on_results_screen: false,
            cal_gui_launched_for: std::collections::HashSet::new(),
        }
    }

    /// Arms on the player's own play and fires once when its results screen
    /// shows. The pad drops it if it has no animations or a map started.
    fn results_animation(
        &mut self,
        is_playing: bool,
        failed: bool,
        other_player: bool,
        results_grade: Option<String>,
        actions: &mut Vec<RuntimeAction>,
    ) {
        if is_playing {
            self.results_armed = !other_player && !failed;
            self.on_results_screen = false;
            return;
        }
        let Some(grade) = results_grade else {
            self.results_armed = false;
            self.on_results_screen = false;
            return;
        };
        // Decided once per visit, on its first frame
        if std::mem::replace(&mut self.on_results_screen, true) {
            return;
        }
        if !std::mem::take(&mut self.results_armed) {
            info!("Results screen ({grade}): no animation, not right after the player's own play");
            return;
        }
        let Some(trigger) = Trigger::from_grade(&grade) else {
            info!("Results screen ({grade}): no animation for this grade");
            return;
        };
        let animation = self.state.config.result_animations.get(trigger);
        if animation == result_anim::NONE {
            info!("Results screen ({grade}): animation set to None");
        } else if self.state.device_connected && !self.state.foreign_pad {
            info!(
                "Results screen ({grade}): playing {}",
                result_anim::name(animation)
            );
            actions.push(RuntimeAction::PlayAnimation { animation, grade });
        }
    }

    /// Whether this attempt's presses should come from the pad
    fn pad_times_presses(&self) -> bool {
        self.pad_press_times && self.state.device_connected && !self.state.foreign_pad
    }

    /// Someone else's play (tosu's player is not the profile): measured from
    /// tosu's counters, which run from the replay, shown, never saved
    fn watch_replay(&mut self) {
        let Some(tracker) = self.tap_attempt.as_mut() else {
            return;
        };
        if tracker.is_replay() {
            return;
        }
        info!("Another player's play (a replay?): its tap rate is shown but not saved");
        tracker.mark_replay();
        if self.press_source != PressSource::Tosu {
            tracker.coarse_timing();
            self.press_source = PressSource::Tosu;
            for (d1, d2, at) in std::mem::take(&mut self.tosu_pending) {
                tracker.presses(d1, d2, at);
            }
        }
        self.publish_tap_attempt();
    }

    /// tosu counted `d1`/`d2` new presses at `at`. A pad that times its own
    /// presses is the source while it sends them; tosu's counters, which also
    /// run during a replay, only stand in when it does not.
    fn tosu_presses(&mut self, d1: u32, d2: u32, at: Instant) {
        match self.press_source {
            PressSource::Pad => return,
            PressSource::Tosu => {}
            PressSource::Undecided if !self.pad_times_presses() => {
                self.press_source = PressSource::Tosu;
                info!("Tap rate for this attempt from tosu (this pad does not time its presses)");
                if let Some(tracker) = self.tap_attempt.as_mut() {
                    tracker.coarse_timing();
                }
            }
            PressSource::Undecided => {
                self.tosu_pending.push((d1, d2, at));
                let seen: u32 = self.tosu_pending.iter().map(|(a, b, _)| a + b).sum();
                if seen < TOSU_ONLY_PRESSES {
                    return;
                }
                // tosu counts presses the pad does not: your own replay, or
                // another keyboard. Shown from tosu, not saved as yours.
                info!("tosu counts presses the pad does not (a replay?): shown but not saved");
                self.press_source = PressSource::Tosu;
                if let Some(tracker) = self.tap_attempt.as_mut() {
                    tracker.coarse_timing();
                    tracker.mark_replay();
                    for (d1, d2, at) in self.tosu_pending.drain(..) {
                        tracker.presses(d1, d2, at);
                    }
                }
                self.publish_tap_attempt();
                return;
            }
        }
        if let Some(tracker) = self.tap_attempt.as_mut() {
            tracker.presses(d1, d2, at);
            self.publish_tap_attempt();
        }
    }

    fn pad_presses(&mut self, now_us: u64, presses: &[(u8, u64)], received: Instant) {
        let Some(zero) = received.checked_sub(Duration::from_micros(now_us)) else {
            return;
        };
        let epoch = *self.pad_epoch.get_or_insert(zero);
        let epoch = epoch.min(zero);
        self.pad_epoch = Some(epoch);
        if self.state.mode != RuntimeMode::Playing || self.press_source == PressSource::Tosu {
            return;
        }
        let Some(tracker) = self.tap_attempt.as_mut() else {
            return;
        };
        let origin = tracker.origin();
        let mut fed = false;
        for &(key, t_us) in presses {
            let at = epoch + Duration::from_micros(t_us);
            // Pressed before this attempt began (a retry's last presses)
            if at < origin {
                continue;
            }
            // The pad sends game keys only; the lowest is the first finger
            // whichever keys they are (Z/C plays key 3 as the second)
            let (k1, k2) = match self.state.config.game_key_slot(key) {
                Some(0) => (1, 0),
                Some(_) => (0, 1),
                // Firmware predating game keys sends keys 1 and 2
                None if key == 1 => (1, 0),
                None => (0, 1),
            };
            tracker.presses(k1, k2, at);
            fed = true;
        }
        if fed {
            if self.press_source != PressSource::Pad {
                info!("Tap rate for this attempt from the pad's own key timestamps");
            }
            self.press_source = PressSource::Pad;
            self.tosu_pending.clear();
            self.publish_tap_attempt();
        }
    }

    /// What is still to be saved as the daemon stops: the tap rate of ended
    /// attempts and the history period, as the IDLE tick would save them.
    /// Nothing outside IDLE, where storage writes are off (P1-3).
    pub fn flush_on_shutdown(&mut self) -> Option<RuntimeAction> {
        if self.state.mode != RuntimeMode::Idle || self.state.storage_error.is_some() {
            return None;
        }
        let period_days = self
            .state
            .tap
            .period_unsaved
            .then_some(self.state.tap.snapshot.period_days);
        if self.tap_unsaved.is_empty() && period_days.is_none() {
            return None;
        }
        self.state.tap.period_unsaved = false;
        Some(RuntimeAction::SaveTapStats {
            attempts: std::mem::take(&mut self.tap_unsaved),
            period_days,
        })
    }

    /// Attempts a `SaveTapStats` could not write go back in the queue, ahead
    /// of anything that ended since. Called outside [`apply_event`], so it
    /// touches only the controller's own fields; the shared count catches up
    /// on the next event.
    pub fn requeue_tap_attempts(&mut self, mut attempts: Vec<AttemptStats>) {
        attempts.append(&mut self.tap_unsaved);
        self.tap_unsaved = attempts;
        self.cap_unsaved();
    }

    fn cap_unsaved(&mut self) {
        let excess = self.tap_unsaved.len().saturating_sub(MAX_UNSAVED_ATTEMPTS);
        if excess > 0 {
            warn!(
                "Dropping {} unsaved tap rate attempts: storage has been unavailable",
                excess
            );
            self.tap_unsaved.drain(..excess);
        }
    }

    fn start_tap_attempt(&mut self, beatmap: BeatmapRef, now: Instant) {
        self.finish_tap_attempt();
        self.press_source = PressSource::Undecided;
        self.tosu_pending.clear();
        self.tap_attempt = Some(AttemptTracker::new(beatmap, now, chrono::Utc::now()));
        self.publish_tap_attempt();
    }

    /// Ends the attempt being played, if any: it becomes `last`, keeps its
    /// average and peak on the pad until the next one starts, and is queued
    /// for the history if it has enough presses
    fn finish_tap_attempt(&mut self) {
        let Some(tracker) = self.tap_attempt.take() else {
            return;
        };
        let stats = tracker.finish(chrono::Utc::now());
        self.data_sync
            .ingest(tap_rate::attempt_ui_values(Some(&stats)));
        if stats.is_recordable() {
            self.tap_unsaved.push(stats.clone());
            self.cap_unsaved();
        }
        let snapshot = &mut self.state.tap.snapshot;
        snapshot.current = None;
        snapshot.last = Some(stats);
        snapshot.unsaved_attempts = self.tap_unsaved.len();
    }

    fn publish_tap_attempt(&mut self) {
        let snapshot = self.tap_attempt.as_ref().map(AttemptTracker::snapshot);
        self.data_sync
            .ingest(tap_rate::attempt_ui_values(snapshot.as_ref()));
        self.state.tap.snapshot.current = snapshot;
    }

    /// Puts the history into `data_sync` when it changed (IPC and the action
    /// handlers write it into the shared state), or after `data_sync` lost it
    fn publish_tap_history(&mut self, force: bool) {
        let history = &self.state.tap.snapshot.history;
        if force || *history != self.tap_published_history {
            self.data_sync
                .ingest(tap_rate::history_ui_values(history.as_ref()));
            self.tap_published_history = history.clone();
        }
    }

    /// Supplies this install's identity (§W3-1). Set once at startup, before
    /// any pad can connect.
    pub fn set_install_id(&mut self, install_id: Option<String>) {
        self.state.install_id = install_id;
    }

    /// Whether the pad is told it is in a map: the player's own, not a
    /// replay or spectated play (D8-05)
    fn pad_in_map(&self) -> bool {
        self.state.mode == RuntimeMode::Playing && !self.watching_other
    }

    fn pc_is_ahead_of_pad(&self) -> bool {
        pc_is_ahead(self.state.pc_counters.as_ref(), &self.state.counters)
    }

    fn ownership_of(&self, owner_id: &[u8]) -> Ownership {
        if self.state.install_id.is_none() {
            // No identity to compare against and none to write. Behave exactly
            // as before this feature existed rather than prompting about
            // something the user cannot resolve.
            return Ownership::NoIdentity;
        }
        if crate::identity::is_unclaimed(owner_id) {
            return Ownership::Unclaimed;
        }
        if crate::identity::owns(self.state.install_id.as_deref(), owner_id) {
            return Ownership::Ours;
        }
        Ownership::Someone
    }

    pub fn on_event(&mut self, event: RuntimeEvent, now: Instant) -> Vec<RuntimeAction> {
        let mut actions = Vec::new();

        match event {
            RuntimeEvent::DeviceConnected(info, dev_cfg) => {
                // Checked before anything else: a pad speaking another protocol
                // is not adopted in any way. Its config is not saved, it is not
                // "connected" (so Tick neither polls nor syncs it), and the
                // counters its HelloAck just wrote into the state are put back.
                let pre_hello_counters = self.pre_hello_counters.take();
                if info.protocol_version != opad_protocol::DEVICE_PROTOCOL_VERSION {
                    warn!(
                        "{} speaks protocol {}; leaving it alone until its firmware or this app is updated",
                        info.device_id, info.protocol_version
                    );
                    self.state.incompatible = Some(IncompatibleDevice {
                        firmware_version: info.firmware_version.clone(),
                        protocol_version: info.protocol_version,
                        device_id: info.device_id.clone(),
                        board_profile: info.board_profile.clone(),
                        running_partition: info.running_partition.clone(),
                    });
                    self.state.device_connected = false;
                    self.state.counters_source = CounterSource::Pc;
                    self.state.esp_counters = None;
                    if let Some(c) = pre_hello_counters {
                        self.state.counters = c;
                    }
                    self.reported_owner = None;
                    return actions;
                }
                self.state.incompatible = None;
                self.state.device_connected = true;
                self.state.counters_source = CounterSource::Device;
                // Plugged in just now: in use, screen on
                self.state.pad_activity = PadActivity::default();
                self.state.pad_activity.used_now();

                // A pad we have counters for, reporting a factory-fresh NVS:
                // its flash was erased. Its config is the firmware default, not
                // a choice anyone made, so ours is pushed rather than replaced.
                let c = &self.state.counters;
                let nvs_wiped = self.known_devices.contains(&info.device_id)
                    && c.counter_generation <= 1
                    && c.lifetime_key1 == 0
                    && c.lifetime_key2 == 0
                    && self.state.pc_counters.as_ref().is_some_and(|pc| {
                        pc.device_id == info.device_id
                            && (pc.lifetime_key1 > 0 || pc.lifetime_key2 > 0)
                    });
                self.state.nvs_restore_pending = nvs_wiped;
                if nvs_wiped {
                    warn!(
                        "{} came back with blank counters (NVS erased?); restoring them from this PC",
                        info.device_id
                    );
                }

                if let Some(cfg) = dev_cfg.as_ref().filter(|_| !nvs_wiped) {
                    let mut adopted = cfg.clone();
                    if adopted.tosu_endpoint.trim().is_empty() {
                        adopted.tosu_endpoint = if self.state.config.tosu_endpoint.trim().is_empty()
                        {
                            opad_model::DeviceConfig::default().tosu_endpoint
                        } else {
                            self.state.config.tosu_endpoint.clone()
                        };
                    }
                    // The pad does not keep these: they stay this PC's
                    adopted.result_animations = self.state.config.result_animations;
                    self.state.config = adopted.clone();
                    if self.state.mode == RuntimeMode::Idle {
                        actions.push(RuntimeAction::SaveDeviceConfig(adopted));
                    } else {
                        // Writes are blocked mid-map: the next sync saves it
                        self.pending_ops.pending_saved_config = Some(adopted);
                    }
                }

                self.state.device_info = Some(info.clone());
                self.state.esp_counters = Some(self.state.counters.clone());

                // Ownership is decided here, in the same HelloAck that brought
                // the counters, and *before* anything reconciles them. R3 was
                // exactly this bug in its replacement form: the connect handler
                // saw the previous pad's counters, the prompt never fired, and
                // old counters were saved under the new device_id (§W3-3).
                let owner = self.reported_owner.take().unwrap_or_default();
                match self.ownership_of(&owner) {
                    Ownership::NoIdentity | Ownership::Ours => {
                        self.state.pending_takeover = None;
                        self.state.foreign_pad = false;
                    }
                    Ownership::Unclaimed => {
                        // The common case, and it is silent: a pad nobody owns
                        // is claimed on first connect with no prompt.
                        self.state.pending_takeover = None;
                        self.state.foreign_pad = false;
                        actions.push(RuntimeAction::ClaimOwnership);
                    }
                    Ownership::Someone => {
                        self.state.pending_takeover = Some(PendingTakeover {
                            device_id: info.device_id.clone(),
                            device_key1: self.state.counters.lifetime_key1,
                            device_key2: self.state.counters.lifetime_key2,
                        });
                        self.state.foreign_pad = true;
                        actions.push(RuntimeAction::TakeOverIfPadIsAhead);
                    }
                }

                let is_known = self.known_devices.contains(&info.device_id);
                if !is_known {
                    if self.known_devices.is_empty() && !self.has_initial_db_entry {
                        self.has_initial_db_entry = true;
                        self.known_devices.insert(info.device_id.clone());
                        if self.state.mode == RuntimeMode::Idle {
                            actions.push(RuntimeAction::SaveInitialDeviceState(
                                info.clone(),
                                self.state.counters.clone(),
                            ));
                            actions
                                .push(RuntimeAction::TouchDeviceLastSeen(info.device_id.clone()));
                        } else {
                            self.pending_ops.pending_last_seen = Some(info.device_id.clone());
                        }
                    } else if self.state.counters.counter_generation <= 1
                        && self.state.counters.lifetime_key1 < 1000
                        && self.state.counters.lifetime_key2 < 1000
                        // Restoring only makes sense if it gives back presses
                        && self.pc_is_ahead_of_pad()
                    {
                        // The pad whose counters were just compared: the
                        // latest one this PC saw, not any known pad (D2-03)
                        let prev_id = self
                            .state
                            .pc_counters
                            .as_ref()
                            .map(|c| c.device_id.clone())
                            .filter(|id| !id.is_empty())
                            .unwrap_or_else(|| "previous".to_string());
                        self.state.pending_replacement = Some(prev_id);
                    } else {
                        self.known_devices.insert(info.device_id.clone());
                        if self.state.mode == RuntimeMode::Idle {
                            actions.push(RuntimeAction::SaveInitialDeviceState(
                                info.clone(),
                                self.state.counters.clone(),
                            ));
                            actions
                                .push(RuntimeAction::TouchDeviceLastSeen(info.device_id.clone()));
                        } else {
                            self.pending_ops.pending_last_seen = Some(info.device_id.clone());
                        }
                    }
                } else if self.state.mode == RuntimeMode::Idle {
                    actions.push(RuntimeAction::TouchDeviceLastSeen(info.device_id.clone()));
                } else {
                    self.pending_ops.pending_last_seen = Some(info.device_id.clone());
                }

                actions.push(RuntimeAction::SendTimeSync);
                actions.push(RuntimeAction::RequestDeviceStatus);
                if (dev_cfg.is_none() || nvs_wiped) && !self.state.foreign_pad {
                    actions.push(RuntimeAction::SendConfig(self.state.config.clone()));
                }
                actions.push(RuntimeAction::SendHostStatus {
                    tosu_connected: self.state.tosu_connected,
                    is_playing: self.pad_in_map(),
                    play_id: self.play_id,
                    osu_active: self.state.osu_active,
                });
                self.data_sync.reset_sent();

                if !self.state.foreign_pad {
                    for (screen, layout) in &self.state.custom_layouts {
                        actions.push(RuntimeAction::SendLayout(*screen, layout.clone()));
                    }
                }

                if self.state.storage_error.is_none()
                    // A pad owned by another install syncs nothing until the
                    // user answers: no counter may ever be written under the
                    // wrong owner (§W3-3).
                    && self.state.may_touch_pad()
                    && self.state.mode == RuntimeMode::Idle
                {
                    actions.push(RuntimeAction::TriggerSync);
                }

                self.last_periodic_sync = now;
                self.last_periodic_time_sync = now;
                self.last_synced_counters = Some(self.state.counters.clone());
            }

            RuntimeEvent::DeviceOwnership(owner_id) => {
                // Recorded, not judged. The decision belongs in the connect
                // arm, where the pad's identity and counters are also known.
                self.reported_owner = Some(owner_id);
                // The first event of a HelloAck, so the counters are still the
                // ones from before this pad spoke
                self.pre_hello_counters = Some(self.state.counters.clone());
            }

            RuntimeEvent::DeviceDisconnected => {
                self.state.device_connected = false;
                self.pad_press_times = false;
                self.pad_epoch = None;
                self.state.counters_source = CounterSource::Pc;
                self.state.esp_counters = None;
                // Never carry one pad's owner into the next pad's connect
                self.reported_owner = None;
                self.pre_hello_counters = None;
                self.state.incompatible = None;
                self.state.pending_takeover = None;
                self.state.foreign_pad = false;
                self.state.he_calibration = None;
                self.state.latest_he_progress = None;
                self.state.key3 = None;
            }

            RuntimeEvent::DeviceCounters(c) => {
                let total = |a: u64, b: u64| a.saturating_add(b);
                if total(c.lifetime_key1, c.lifetime_key2)
                    > total(
                        self.state.counters.lifetime_key1,
                        self.state.counters.lifetime_key2,
                    )
                {
                    self.state.pad_activity.used_now();
                }
                self.state.counters.lifetime_key1 = c.lifetime_key1;
                self.state.counters.lifetime_key2 = c.lifetime_key2;
                if !c.device_id.is_empty() {
                    self.state.counters.device_id = c.device_id;
                    self.state.counters.counter_generation = c.counter_generation;
                } else {
                    self.state.counters.map_key1 = c.map_key1;
                    self.state.counters.map_key2 = c.map_key2;
                }
                self.state.esp_counters = Some(self.state.counters.clone());
            }

            RuntimeEvent::DeviceStatus {
                latency,
                he_calibration,
                key3,
                display_asleep,
            } => {
                self.state.latency = Some(latency);
                // The sleep and wake log events only say when it changes: a
                // pad whose screen fell asleep before this daemon connected
                // says so here
                self.state.pad_activity.display_asleep = display_asleep;
                let three_keys = self
                    .state
                    .device_info
                    .as_ref()
                    .is_some_and(|i| i.key_count >= 3);
                self.state.key3 = three_keys.then_some(key3);
                // Only HelloAck.he_calibration says the pad can calibrate.
                // Firmware from before the calibration flow (e23a43e..83c821d)
                // sends HeCalibrationStatus on every pad, MX ones included,
                // with both keys uncalibrated.
                let capable = self
                    .state
                    .device_info
                    .as_ref()
                    .is_some_and(|i| i.he_calibration);
                if !capable {
                    self.state.he_calibration = None;
                } else {
                    let uncalibrated = he_calibration.as_ref().is_some_and(|cal| {
                        cal.is_locked
                            || !cal.key1_calibrated
                            || !cal.key2_calibrated
                            || (three_keys && !cal.key3_calibrated)
                    });
                    self.state.he_calibration = he_calibration;
                    let pad = self
                        .state
                        .device_info
                        .as_ref()
                        .map(|i| i.device_id.clone())
                        .unwrap_or_default();
                    if uncalibrated && self.cal_gui_launched_for.insert(pad) {
                        actions.push(RuntimeAction::LaunchGuiCalibration);
                    }
                }
            }

            RuntimeEvent::DeviceHeCalibrationProgress(prog) => {
                if !self.state.device_connected
                    || !self
                        .state
                        .device_info
                        .as_ref()
                        .is_some_and(|i| i.he_calibration)
                {
                    return actions;
                }
                let success = prog.stage == opad_model::HeCalStage::Success;
                self.state.latest_he_progress = Some(prog);
                if success {
                    actions.push(RuntimeAction::RequestDeviceStatus);
                }
            }

            RuntimeEvent::DeviceLogBatch(batch) => {
                for ev in batch.events {
                    match ev.event_id {
                        opad_model::diag::DIAG_EVENT_DISPLAY_SLEEP => {
                            self.state.pad_activity.display_asleep = true
                        }
                        opad_model::diag::DIAG_EVENT_DISPLAY_WAKE => {
                            self.state.pad_activity.display_asleep = false;
                            self.state.pad_activity.used_now();
                        }
                        _ => {}
                    }
                    if ev.event_id == DIAG_EVENT_NVS_ERASED
                        && self.state.device_connected
                        && !self.state.foreign_pad
                        && !self.state.nvs_restore_pending
                    {
                        warn!(
                            "The pad reports its NVS was erased; restoring counters from this PC"
                        );
                        self.state.nvs_restore_pending = true;
                        if self.state.mode == RuntimeMode::Idle && self.state.may_touch_pad() {
                            actions.push(RuntimeAction::TriggerSync);
                        }
                    }
                    let level = match ev.level {
                        0 => LogLevel::Debug,
                        1 => LogLevel::Info,
                        2 => LogLevel::Warn,
                        3 => LogLevel::Error,
                        _ => LogLevel::Info,
                    };
                    let msg = if ev.event_id != 0 {
                        opad_model::diag::format_diag_event(ev.event_id, ev.arg0, ev.arg1)
                    } else if !ev.message.is_empty() {
                        ev.message
                    } else {
                        format!("ESP event {}", ev.event_id)
                    };
                    // The HE debug firmware tags its lines ("he.*") and its
                    // timing matters, so those keep the pad's own clock
                    let (tag, message) = if ev.tag.starts_with("he.") {
                        (ev.tag, format!("[{:>9} ms] {}", ev.timestamp_ms, msg))
                    } else {
                        ("firmware".to_string(), msg)
                    };
                    actions.push(RuntimeAction::PushEspLog {
                        level,
                        tag,
                        message,
                    });
                }
            }

            RuntimeEvent::TosuTelemetry {
                is_playing,
                live_time_ms,
                values,
                beatmap,
                failed,
                clock,
                other_player,
                results_grade,
            } => {
                let current_mode = self.state.mode;
                self.data_sync.ingest(values.iter().cloned());
                self.state.ui_values = values;

                if is_playing {
                    let rewound = self
                        .last_live_ms
                        .is_some_and(|prev| live_time_ms < prev - RETRY_REWIND_MS);
                    let new_attempt = current_mode != RuntimeMode::Playing || rewound;
                    self.last_live_ms = Some(live_time_ms);
                    if new_attempt {
                        self.play_id = self.play_id.wrapping_add(1);
                        // A fail flag still up from the attempt before is
                        // not this one failing
                        self.last_failed = failed;
                        self.start_tap_attempt(beatmap, now);
                    } else if failed && !self.last_failed {
                        // Failed: the attempt is over, though osu! stays in
                        // its play state until the retry or the exit
                        self.last_failed = true;
                        self.finish_tap_attempt();
                    } else if let Some(tracker) = self.tap_attempt.as_mut() {
                        tracker.update_beatmap(beatmap);
                    }
                    if let (Some(tracker), Some(clock)) = (self.tap_attempt.as_mut(), clock) {
                        tracker.song_clock(clock, now);
                    }
                    if other_player {
                        self.watch_replay();
                    }
                    self.watching_other = other_player;

                    if current_mode != RuntimeMode::Playing {
                        self.state.mode = RuntimeMode::Playing;
                        self.cooldown_deadline = None;
                        // A map started inside the backup window: cancel the
                        // pending write outright rather than deferring it. The
                        // next session's sync arms a fresh one.
                        self.backup_deadline = None;
                        self.backup_after_sync = false;
                        actions.push(RuntimeAction::SetStorageWritesAllowed(false));
                    }

                    if new_attempt && self.state.device_connected {
                        actions.push(RuntimeAction::SendHostStatus {
                            tosu_connected: true,
                            // Quick Retry is for the player's own map only
                            is_playing: !other_player,
                            play_id: self.play_id,
                            osu_active: self.state.osu_active,
                        });
                        self.last_host_status = now;
                        let playing_hz = self.state.config.gameplay_display_hz;
                        let changes = self.data_sync.take_changes(true, playing_hz, true);
                        if !changes.is_empty() && !self.state.foreign_pad {
                            actions.push(RuntimeAction::SendDataUpdate(changes));
                        }
                    }
                } else if current_mode == RuntimeMode::Playing {
                    self.finish_tap_attempt();
                    self.last_live_ms = None;
                    self.watching_other = false;
                    self.state.mode = RuntimeMode::Cooldown;
                    self.cooldown_deadline = Some(now + COOLDOWN_DURATION);
                    actions.push(RuntimeAction::SetStorageWritesAllowed(false));
                    if self.state.device_connected {
                        actions.push(RuntimeAction::SendHostStatus {
                            tosu_connected: true,
                            is_playing: false,
                            play_id: self.play_id,
                            osu_active: self.state.osu_active,
                        });
                    }
                }
                // After the host status: the play usually ends in this very
                // frame, and the pad ignores animations until it hears so
                self.results_animation(
                    is_playing,
                    failed,
                    other_player,
                    results_grade,
                    &mut actions,
                );
            }

            RuntimeEvent::TosuKeys(keys) => {
                let prev = self.last_keys.replace((keys.k1, keys.k2));
                // Only presses during a play count; menus, song select and
                // anything after a fail never reach the statistics
                if self.state.mode == RuntimeMode::Playing && self.tap_attempt.is_some() {
                    if let Some((k1, k2)) = prev {
                        // osu! restarts its counters with every play: a count
                        // that went down started again from zero
                        let delta = |new: u32, old: u32| if new >= old { new - old } else { new };
                        let (d1, d2) = (delta(keys.k1, k1), delta(keys.k2, k2));
                        if d1 > 0 || d2 > 0 {
                            self.tosu_presses(d1, d2, keys.at);
                        }
                    }
                }
            }

            RuntimeEvent::PadPressTimes(on) => {
                self.pad_press_times = on;
                // A new connection: the pad's clock may have restarted
                self.pad_epoch = None;
            }

            RuntimeEvent::PadPresses {
                now_us,
                presses,
                dropped,
                received,
            } => {
                if dropped > 0 {
                    warn!(
                        "The pad lost {} key presses before it could send them; the tap rate misses them",
                        dropped
                    );
                }
                self.pad_presses(now_us, &presses, received);
            }

            RuntimeEvent::TosuConnectionChanged(connected) => {
                let was_playing = self.state.mode == RuntimeMode::Playing;
                self.state.tosu_connected = connected;
                if !connected {
                    self.finish_tap_attempt();
                    self.last_keys = None;
                }

                if !connected && was_playing {
                    self.state.mode = RuntimeMode::Cooldown;
                    self.cooldown_deadline = Some(now + COOLDOWN_DURATION);
                    actions.push(RuntimeAction::SetStorageWritesAllowed(false));
                    self.last_live_ms = None;
                }
                if !connected {
                    self.data_sync.clear();
                    // Not tosu's: the history stays on the pad, and the
                    // attempt's values go with tosu
                    self.data_sync.ingest(tap_rate::attempt_ui_values(None));
                    self.publish_tap_history(true);
                }
                if self.state.device_connected {
                    actions.push(RuntimeAction::SendHostStatus {
                        tosu_connected: connected,
                        is_playing: false,
                        play_id: self.play_id,
                        osu_active: self.state.osu_active,
                    });
                }
                self.last_host_status = now;
            }

            RuntimeEvent::OsuActiveChanged(active) => {
                self.state.osu_active = active;
                // At once rather than at the next heartbeat: a swipe right
                // after switching to osu! should already reach it
                if self.state.device_connected {
                    actions.push(RuntimeAction::SendHostStatus {
                        tosu_connected: self.state.tosu_connected,
                        is_playing: self.pad_in_map(),
                        play_id: self.play_id,
                        osu_active: active,
                    });
                    self.last_host_status = now;
                }
            }

            RuntimeEvent::Tick(now) => {
                // 1. Cooldown expiration -> SYNC
                if self.state.mode == RuntimeMode::Cooldown {
                    if let Some(deadline) = self.cooldown_deadline {
                        if now >= deadline && !self.state.may_touch_pad() {
                            // Nothing is synced from a pad we are leaving
                            // alone (§W3-3), and its counters are not ours to
                            // back up.
                            self.state.mode = RuntimeMode::Idle;
                            self.cooldown_deadline = None;
                            actions.push(RuntimeAction::SetStorageWritesAllowed(true));
                            // A takeover deferred because the map was on
                            // is tried again now (D2-10)
                            if self.state.pending_takeover.is_some() {
                                actions.push(RuntimeAction::TakeOverIfPadIsAhead);
                            }
                        } else if now >= deadline {
                            self.state.mode = RuntimeMode::Sync;
                            self.cooldown_deadline = None;
                            // A play session just ended, so the sync that
                            // follows is the one that arms a backup.
                            self.backup_after_sync = true;
                            // SYNC is the phase where persistence is allowed again (§11.3)
                            actions.push(RuntimeAction::SetStorageWritesAllowed(true));
                            actions.push(RuntimeAction::TriggerSync);
                        }
                    }
                }

                // 2. Status poll
                if now.duration_since(self.last_status_poll) >= STATUS_POLL_INTERVAL {
                    self.last_status_poll = now;
                    if self.state.device_connected {
                        actions.push(RuntimeAction::RequestDeviceStatus);
                    }
                }

                // 3. Host status heartbeat
                let is_playing = self.state.mode == RuntimeMode::Playing;
                if self.state.device_connected
                    && now.duration_since(self.last_host_status) >= HOST_STATUS_INTERVAL
                {
                    self.last_host_status = now;
                    actions.push(RuntimeAction::SendHostStatus {
                        tosu_connected: self.state.tosu_connected,
                        is_playing: is_playing && !self.watching_other,
                        play_id: self.play_id,
                        osu_active: self.state.osu_active,
                    });
                }

                // 4. UI data updates, with the tap rate brought up to date
                //    first: a rate ends when the tapping stops
                if let Some(tracker) = self.tap_attempt.as_mut() {
                    tracker.advance(now);
                    self.publish_tap_attempt();
                }
                self.publish_tap_history(false);
                self.state.tap.snapshot.unsaved_attempts = self.tap_unsaved.len();
                if self.state.device_connected && !self.state.foreign_pad {
                    let playing_hz = self.state.config.gameplay_display_hz;
                    let changes = self.data_sync.take_changes(is_playing, playing_hz, false);
                    if !changes.is_empty() {
                        actions.push(RuntimeAction::SendDataUpdate(changes));
                    }
                }

                // 5. Periodic idle sync and time sync
                if self.state.device_connected
                    && !self.state.foreign_pad
                    && self.state.mode == RuntimeMode::Idle
                {
                    if now.duration_since(self.last_periodic_time_sync) >= Duration::from_secs(600)
                    {
                        self.last_periodic_time_sync = now;
                        actions.push(RuntimeAction::SendTimeSync);
                        actions.push(RuntimeAction::RequestDeviceStatus);
                    }

                    if now.duration_since(self.last_periodic_sync) >= Duration::from_secs(300) {
                        self.last_periodic_sync = now;
                        let current = &self.state.counters;
                        let changed = match &self.last_synced_counters {
                            Some(prev) => {
                                prev.lifetime_key1 != current.lifetime_key1
                                    || prev.lifetime_key2 != current.lifetime_key2
                            }
                            None => true,
                        };
                        if changed
                            && self.state.storage_error.is_none()
                            && self.state.may_touch_pad()
                        {
                            actions.push(RuntimeAction::TriggerSync);
                        }
                    }
                }

                // 5b. Tap rate statistics are saved in IDLE only (P1-3), like
                //     every other write, and the history window slides
                if self.state.mode == RuntimeMode::Idle && self.state.storage_error.is_none() {
                    let period_days = self
                        .state
                        .tap
                        .period_unsaved
                        .then_some(self.state.tap.snapshot.period_days);
                    if !self.tap_unsaved.is_empty() || period_days.is_some() {
                        self.state.tap.period_unsaved = false;
                        self.last_tap_history_refresh = now;
                        actions.push(RuntimeAction::SaveTapStats {
                            attempts: std::mem::take(&mut self.tap_unsaved),
                            period_days,
                        });
                        self.state.tap.snapshot.unsaved_attempts = 0;
                    } else if now.duration_since(self.last_tap_history_refresh)
                        >= TAP_HISTORY_REFRESH
                    {
                        self.last_tap_history_refresh = now;
                        actions.push(RuntimeAction::RefreshTapHistory);
                    }
                }

                // 6. The automatic counter backup, once the post-play sync has
                //    settled and nothing has started since. The IDLE check is
                //    repeated here rather than trusted from arming time: it is
                //    a storage write, and P1-3 is absolute.
                if let Some(deadline) = self.backup_deadline {
                    if self.state.mode != RuntimeMode::Idle {
                        self.backup_deadline = None;
                    } else if now >= deadline {
                        self.backup_deadline = None;
                        actions.push(RuntimeAction::WriteAutoBackup);
                    }
                }
            }

            RuntimeEvent::SyncCompleted(result) => {
                // Syncs run in the background, so a map may have started meanwhile:
                // never pull the mode out of PLAYING/COOLDOWN or re-enable writes there
                match result {
                    Ok((counters, time)) => {
                        self.state.counters = counters.clone();
                        self.state.pc_counters = Some(counters.clone());
                        self.state.esp_counters = Some(counters.clone());
                        self.state.last_sync_time = Some(time);
                        self.state.last_sync_error = None;
                        self.state.nvs_restore_pending = false;
                        self.last_synced_counters = Some(counters);
                        self.last_periodic_sync = now;
                        self.last_periodic_time_sync = now;
                        if let Some(info) = &self.state.device_info {
                            self.known_devices.insert(info.device_id.clone());
                        }
                    }
                    Err(error) => self.state.last_sync_error = Some(error),
                }
                if self.state.mode == RuntimeMode::Sync {
                    self.state.mode = RuntimeMode::Idle;
                }
                if self.state.mode == RuntimeMode::Idle {
                    actions.push(RuntimeAction::SetStorageWritesAllowed(true));
                }

                // Arm the automatic backup, but only for the sync that a play
                // session triggered, and only if a new map has not already
                // pulled us back out of IDLE. Armed even when the sync failed:
                // the counters we hold are then the best record there is, and
                // "the pad might die" is exactly the case this exists for.
                if std::mem::take(&mut self.backup_after_sync)
                    && self.state.mode == RuntimeMode::Idle
                {
                    self.backup_deadline = Some(now + AUTO_BACKUP_DELAY);
                }
            }

            RuntimeEvent::SqliteReconnected {
                config,
                layouts,
                stored_device,
            } => {
                self.state.storage_error = None;
                actions.push(RuntimeAction::RefreshTapHistory);
                if let Some(cfg) = config {
                    self.state.config = cfg;
                }
                for (s, l) in layouts {
                    self.state.custom_layouts.insert(s, l);
                }
                if let Some(st) = stored_device {
                    self.state.pc_counters = Some(st);
                }
            }

            RuntimeEvent::SqliteError(err) => {
                self.state.storage_error = Some(err);
            }
        }

        actions
    }
}

/// Whether this PC holds more presses than the pad on either key, i.e. whether
/// siding with the pad would lose any. Only then is the user asked; when the
/// pad has at least as many on both keys its counters are simply kept.
pub fn pc_is_ahead(pc: Option<&CounterState>, pad: &CounterState) -> bool {
    pc.is_some_and(|pc| {
        pc.lifetime_key1 > pad.lifetime_key1 || pc.lifetime_key2 > pad.lifetime_key2
    })
}

/// Runs one event through the controller against the shared state.
///
/// IPC handlers and `perform_sync` write to the shared `DaemonState` directly (config, layouts,
/// counters, replacement choice), so the controller must see those writes and must not overwrite
/// them with a stale copy of its own. The shared state is therefore swapped into the controller
/// for the event and swapped back out under the same lock: the controller works on exactly the
/// shared state, without deep-cloning it (layouts, UI values) twice per event.
pub fn apply_event(
    controller: &mut RuntimeController,
    shared: &Arc<Mutex<DaemonState>>,
    pending_ops: &Arc<Mutex<PendingOperations>>,
    event: RuntimeEvent,
    now: Instant,
) -> Vec<RuntimeAction> {
    let actions = {
        let mut ds = shared.lock();
        // A replacement prompt resolved over IPC: remember the pad so it is not asked again
        if controller.replacement_was_pending && ds.pending_replacement.is_none() {
            if let Some(info) = &ds.device_info {
                controller.known_devices.insert(info.device_id.clone());
            }
        }
        // A panic in on_event takes the whole daemon down (see main), so the
        // shared state is never left holding the spare copy.
        std::mem::swap(&mut controller.state, &mut *ds);
        let actions = controller.on_event(event, now);
        std::mem::swap(&mut controller.state, &mut *ds);
        controller.replacement_was_pending = ds.pending_replacement.is_some();
        actions
    };
    // perform_sync drains the shared queue, so hand over what the controller deferred
    if let Some(id) = controller.pending_ops.pending_last_seen.take() {
        pending_ops.lock().pending_last_seen = Some(id);
    }
    if let Some(cfg) = controller.pending_ops.pending_saved_config.take() {
        pending_ops.lock().pending_saved_config = Some(cfg);
    }
    actions
}

/// Re-reads the tap rate history (issue #2) for the configured period into the shared state. The
/// runtime notices the new value on its next tick and sends it to the pad.
///
/// The two locks are never held together: the state is read, then the
/// storage, then the state written, so this cannot deadlock against a handler
/// that takes them in the other order.
pub fn refresh_tap_history(
    storage: &Arc<Mutex<Option<opad_storage::Storage>>>,
    state: &Arc<Mutex<DaemonState>>,
) {
    let days = state.lock().tap.snapshot.period_days;
    let history = {
        let guard = storage.lock();
        let Some(s) = guard.as_ref() else {
            return;
        };
        match s.tap_history(days, chrono::Utc::now()) {
            Ok(h) => h,
            Err(e) => {
                warn!("Cannot read the tap rate history: {}", e);
                return;
            }
        }
    };
    let mut st = state.lock();
    // The period changed while the storage was being read: that change
    // brought its own history
    if st.tap.snapshot.period_days == days {
        st.tap.snapshot.history = Some(history);
    }
}
