use serde::{Deserialize, Serialize};

mod backup;
pub mod board_test;
mod config;
mod device;
pub mod diag;
mod he;
mod hid;
pub mod log;
pub mod pad_contract;
pub mod paths;
pub mod result_anim;
pub mod swipe;
pub mod tap_rate;
pub mod tosu_source;
pub mod ui_source;

pub use backup::*;
pub use config::*;
pub use device::*;
pub use he::*;
pub use hid::*;

pub use log::{LogEntry, LogLevel, LogSource};
pub use pad_contract::{
    valid_game_keys, valid_hid_usage, BRIGHTNESS_RANGE, DEBOUNCE_US_RANGE, DEFAULT_GAME_KEYS,
    DEFAULT_KEY1_GPIO, DEFAULT_KEY2_GPIO, DEFAULT_KEY3_HID_USAGE, DEFAULT_SWIPE_DOWN,
    DEFAULT_SWIPE_LEFT, DEFAULT_SWIPE_RIGHT, DEFAULT_SWIPE_UP, DISPLAY_SLEEP_NEVER,
    DISPLAY_SLEEP_RANGE, GAMEPLAY_HZ_RANGE, HE_PCT_FULL, HID_USAGE_RANGE,
};

/// Live gameplay telemetry from tosu (§15)
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct GameplayTelemetry {
    pub is_playing: bool,
    pub title: String,
    #[serde(default)]
    pub live_time_ms: f64, // Song position; jumps back on retry
    /// Every UI data source this frame provides (see `ui_source`)
    #[serde(default)]
    pub values: Vec<(u8, ui_source::SourceValue)>,
    /// What is being played, recorded with each attempt's tap rate
    #[serde(default)]
    pub beatmap: tap_rate::BeatmapRef,
    /// The play has failed: the attempt is over even though osu! is still in
    /// its play state until the retry or the exit
    #[serde(default)]
    pub failed: bool,
    /// Song position and note range, for the song rate. None when tosu does
    /// not say where the notes are.
    #[serde(skip)]
    pub clock: Option<tap_rate::SongClock>,
    /// The play is someone else's: a replay, or spectating. Its presses are
    /// not the player's, so its tap rate is not measured.
    #[serde(default)]
    pub other_player: bool,
    /// osu! is on the results screen, showing this rank ("SS", "SH", "A",
    /// ...). None on every other screen.
    #[serde(default)]
    pub results_grade: Option<String>,
}

/// tosu's key counters (`/websocket/v2/precise`), sent when either changes.
/// osu! counts the player's K1/K2 key-downs during a play.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KeyCounts {
    pub k1: u32,
    pub k2: u32,
    /// When this daemon received the frame; the tap rate is measured on it
    pub at: std::time::Instant,
}
