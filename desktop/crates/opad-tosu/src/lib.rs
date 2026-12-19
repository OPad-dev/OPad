use futures_util::{SinkExt, StreamExt};
use opad_model::paths;
use opad_model::tap_rate::{BeatmapRef, SongClock};
pub use opad_model::tosu_source::{TosuOrigin, TosuSource};
use opad_model::ui_source::{self as src, SourceValue};
use opad_model::{GameplayTelemetry, KeyCounts};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::net::TcpStream;
use tokio::sync::{broadcast, watch};
use tokio_tungstenite::connect_async;
use tracing::{debug, info, warn};

pub mod offsets;

/// tosu's v2 WebSocket; the legacy `/ws` endpoint uses the gosumemory schema instead
pub const DEFAULT_TOSU_ENDPOINT: &str = "ws://127.0.0.1:24050/websocket/v2";

pub struct TosuManager {
    endpoint: String,
    telemetry_tx: broadcast::Sender<GameplayTelemetry>,
    keys_tx: broadcast::Sender<KeyCounts>,
    connected_tx: watch::Sender<bool>,
}

impl TosuManager {
    pub fn new(endpoint: String) -> (Self, broadcast::Receiver<GameplayTelemetry>) {
        let (tx, rx) = broadcast::channel(32);
        let (keys_tx, _) = broadcast::channel(256);
        let (connected_tx, _) = watch::channel(false);
        (
            Self {
                endpoint: normalize_endpoint(&endpoint),
                telemetry_tx: tx,
                keys_tx,
                connected_tx,
            },
            rx,
        )
    }

    pub fn subscribe(&self) -> broadcast::Receiver<GameplayTelemetry> {
        self.telemetry_tx.subscribe()
    }

    /// Whether the tosu WebSocket is currently connected
    pub fn subscribe_connected(&self) -> watch::Receiver<bool> {
        self.connected_tx.subscribe()
    }

    /// osu!'s K1/K2 key-down counters, from tosu's precise socket
    pub fn subscribe_keys(&self) -> broadcast::Receiver<KeyCounts> {
        self.keys_tx.subscribe()
    }

    /// Spawns the background tosu worker loops with auto-reconnect: the v2
    /// state socket, and the precise socket for the key counters
    pub fn start(self) {
        if let Some(precise) = precise_endpoint(&self.endpoint) {
            tokio::spawn(follow_keys(precise, self.keys_tx.clone()));
        }
        tokio::spawn(async move {
            loop {
                debug!("Connecting to tosu WebSocket at {}", self.endpoint);
                match connect_async(&self.endpoint).await {
                    Ok((stream, _)) => {
                        info!("Connected to tosu WebSocket at {}", self.endpoint);
                        self.connected_tx.send_replace(true);
                        pump_v2_frames(stream, &self.telemetry_tx, OSU_GONE_AFTER).await;
                        info!("tosu WebSocket disconnected");
                        self.connected_tx.send_replace(false);
                    }
                    Err(e) => {
                        debug!(
                            "tosu WebSocket connection failed (tosu not running?): {}",
                            e
                        );
                    }
                }

                // Wait before reconnecting
                tokio::time::sleep(Duration::from_millis(2500)).await;
            }
        });
    }
}

/// How long tosu may stay connected without sending a state frame before osu!
/// counts as gone. tosu sends one every 150 ms (`POLL_RATE`) while osu! runs,
/// and nothing at all once osu! exits, with the socket still open (D8-01).
const OSU_GONE_AFTER: Duration = Duration::from_secs(3);

/// What the runtime is told when osu! goes away: not playing, osu! down. It
/// ends a map osu! was closed or crashed in, exactly like a menu frame would.
fn osu_gone_telemetry() -> GameplayTelemetry {
    GameplayTelemetry {
        is_playing: false,
        values: vec![(src::STATUS_OSU, SourceValue::Number(0.0))],
        ..GameplayTelemetry::default()
    }
}

/// Passes tosu's v2 state frames on until the socket closes. A stream that
/// goes quiet for `gone_after` sends [`osu_gone_telemetry`] once; the next
/// real frame takes over again.
async fn pump_v2_frames<S, E>(
    mut stream: S,
    telemetry_tx: &broadcast::Sender<GameplayTelemetry>,
    gone_after: Duration,
) where
    S: futures_util::Stream<Item = Result<tokio_tungstenite::tungstenite::Message, E>> + Unpin,
    E: std::fmt::Display,
{
    let mut last_frame = tokio::time::Instant::now();
    let mut gone = false;
    loop {
        let msg = tokio::select! {
            msg = stream.next() => msg,
            _ = tokio::time::sleep_until(last_frame + gone_after), if !gone => {
                info!("tosu sent nothing for {gone_after:?}: osu! is gone");
                gone = true;
                let _ = telemetry_tx.send(osu_gone_telemetry());
                continue;
            }
        };
        match msg {
            Some(Ok(msg)) if msg.is_close() => {
                warn!("tosu WebSocket received close frame");
                break;
            }
            Some(Ok(msg)) => {
                let Ok(text) = msg.to_text() else { continue };
                if let Some(telemetry) = parse_tosu_v2_json(text) {
                    last_frame = tokio::time::Instant::now();
                    gone = false;
                    let _ = telemetry_tx.send(telemetry);
                }
            }
            Some(Err(e)) => {
                warn!("Error reading tosu WebSocket frame: {}", e);
                break;
            }
            None => break,
        }
    }
}

/// Follows tosu's precise socket, which it polls every few milliseconds, and
/// passes on the key counters only when they change.
///
/// tosu has no tap rate of its own, only these counters, so the daemon works
/// the rate out from them (issue #2). The frame's arrival time is the press
/// time: tosu reads osu!'s memory every few ms, which is fine-grained enough
/// for a rate averaged over several presses.
async fn follow_keys(endpoint: String, keys_tx: broadcast::Sender<KeyCounts>) {
    loop {
        if let Ok((mut stream, _)) = connect_async(&endpoint).await {
            debug!("Following tosu key counters at {}", endpoint);
            // Only the counters: the full frame carries hitErrors, which
            // grows for the whole map, 100 times a second (D8-08). tosu
            // reads "applyFilters:<json array>" (server/utils/commands.ts).
            let _ = stream
                .send(tokio_tungstenite::tungstenite::Message::text(
                    PRECISE_FILTERS,
                ))
                .await;
            let mut last: Option<(u32, u32)> = None;
            while let Some(Ok(msg)) = stream.next().await {
                if msg.is_close() {
                    break;
                }
                let Ok(text) = msg.to_text() else { continue };
                let Some(counts) = parse_precise_keys(text) else {
                    continue;
                };
                if last != Some(counts) {
                    last = Some(counts);
                    let _ = keys_tx.send(KeyCounts {
                        k1: counts.0,
                        k2: counts.1,
                        at: Instant::now(),
                    });
                }
            }
            debug!("tosu precise socket closed");
        }
        tokio::time::sleep(Duration::from_millis(2500)).await;
    }
}

/// K1 and K2 key-down counts from a `/websocket/v2/precise` frame
/// The precise socket's filter: just the key counters
const PRECISE_FILTERS: &str = r#"applyFilters:["keys"]"#;

pub fn parse_precise_keys(json_str: &str) -> Option<(u32, u32)> {
    let root: serde_json::Value = serde_json::from_str(json_str).ok()?;
    let count = |key: &str| {
        root.pointer(&format!("/keys/{key}/count"))
            .and_then(|v| v.as_u64())
            .map(|c| c.min(u64::from(u32::MAX)) as u32)
    };
    Some((count("k1")?, count("k2")?))
}

/// "ws://host:24050/websocket/v2" -> "ws://host:24050/websocket/v2/precise".
/// None for an endpoint that is not tosu's v2 socket.
fn precise_endpoint(endpoint: &str) -> Option<String> {
    endpoint
        .trim_end_matches('/')
        .ends_with("/websocket/v2")
        .then(|| format!("{}/precise", endpoint.trim_end_matches('/')))
}

/// Map stored legacy endpoints (`/ws`, gosumemory schema) onto the v2 endpoint this parser reads
fn normalize_endpoint(endpoint: &str) -> String {
    match endpoint.strip_suffix("/ws") {
        Some(base) => format!("{}/websocket/v2", base),
        None => endpoint.to_string(),
    }
}

/// Parses a tosu v2 WebSocket payload defensively (§15).
///
/// Tolerant on purpose, against a tosu newer or older than the pinned
/// v4.26.2: a missing field becomes `Clear` (or the default), unknown ones are
/// ignored, and only a frame without `/state/number` is refused. The JSON
/// pointers below are everything OPad reads from tosu; `scripts/tosu_fields.py`
/// checks each of them against a new tosu's types (`tosu-watch.yml`).
pub fn parse_tosu_v2_json(json_str: &str) -> Option<GameplayTelemetry> {
    let root: serde_json::Value = serde_json::from_str(json_str).ok()?;
    // Reject payloads that are not v2 state frames
    let state_num = root.pointer("/state/number")?.as_i64()?;

    let num = |ptr: &str| root.pointer(ptr).and_then(|v| v.as_f64());
    let text = |ptr: &str| {
        root.pointer(ptr)
            .and_then(|v| v.as_str())
            .filter(|s| !s.is_empty())
            .map(str::to_string)
    };
    let as_num = |v: Option<f64>| v.map_or(SourceValue::Clear, SourceValue::Number);
    let as_text = |v: Option<String>| v.map_or(SourceValue::Clear, SourceValue::Text);

    // Read once, used in several places below
    let title = text("/beatmap/title");
    let artist = text("/beatmap/artist");
    let difficulty = text("/beatmap/version");
    let mods_name = text("/play/mods/name");
    let state_name = text("/state/name");
    let player = text("/play/playerName");
    let profile_name = text("/profile/name");
    // The play's mods by acronym. tosu sends the acronyms as an array next
    // to the joined name, and lazer's are not all two letters ("SV2"), so the
    // name is only split when the array is missing (D8-06)
    let mod_on = |acronym: &str| match root.pointer("/play/mods/array").and_then(|v| v.as_array()) {
        Some(mods) => mods.iter().any(|m| {
            m.pointer("/acronym")
                .and_then(|a| a.as_str())
                .is_some_and(|a| a.eq_ignore_ascii_case(acronym))
        }),
        None => has_mod(mods_name.as_deref().unwrap_or(""), acronym),
    };

    let live = num("/beatmap/time/live");
    let clock = match (
        live,
        num("/beatmap/time/firstObject"),
        num("/beatmap/time/lastObject"),
    ) {
        (Some(live_ms), Some(first_object_ms), Some(last_object_ms))
            if last_object_ms > first_object_ms =>
        {
            Some(SongClock {
                live_ms,
                first_object_ms,
                last_object_ms,
                // DT 1.5, HT 0.75, or a custom rate; 1 when tosu omits it
                rate: num("/play/mods/rate")
                    .filter(|r| r.is_finite() && *r > 0.0)
                    .unwrap_or(1.0),
            })
        }
        _ => None,
    };
    // Progress between the first and last hit object, matching osu!'s own progress bar
    let (elapsed, remaining, length, progress) = match &clock {
        Some(c) => {
            let (live, first, last) = (c.live_ms, c.first_object_ms, c.last_object_ms);
            (
                Some((live - first).max(0.0)),
                Some((last - live).max(0.0)),
                Some(last - first),
                Some(((live - first) / (last - first)).clamp(0.0, 1.0)),
            )
        }
        None => (None, None, None, None),
    };

    let values = vec![
        (src::MAP_TITLE, as_text(title.clone())),
        (src::MAP_ARTIST, as_text(artist.clone())),
        (src::MAP_MAPPER, as_text(text("/beatmap/mapper"))),
        (src::MAP_DIFFICULTY, as_text(difficulty.clone())),
        (src::MAP_STATUS, as_text(text("/beatmap/status/name"))),
        (src::MAP_STARS, as_num(num("/beatmap/stats/stars/total"))),
        (
            src::MAP_STARS_LIVE,
            as_num(num("/beatmap/stats/stars/live")),
        ),
        (src::MAP_AR, as_num(num("/beatmap/stats/ar/converted"))),
        (src::MAP_CS, as_num(num("/beatmap/stats/cs/converted"))),
        (src::MAP_OD, as_num(num("/beatmap/stats/od/converted"))),
        (src::MAP_HP, as_num(num("/beatmap/stats/hp/converted"))),
        (src::MAP_BPM, as_num(num("/beatmap/stats/bpm/common"))),
        (
            src::MAP_OBJECTS,
            as_num(num("/beatmap/stats/objects/total")),
        ),
        (src::MAP_MAX_COMBO, as_num(num("/beatmap/stats/maxCombo"))),
        (src::MAP_LENGTH, as_num(length)),
        (src::MAP_TIME_ELAPSED, as_num(elapsed)),
        (src::MAP_TIME_REMAINING, as_num(remaining)),
        (src::MAP_PROGRESS, as_num(progress)),
        (
            src::MAP_KIAI,
            as_num(
                root.pointer("/beatmap/isKiai")
                    .and_then(|v| v.as_bool())
                    .map(f64::from),
            ),
        ),
        (src::PLAY_PP, as_num(num("/play/pp/current"))),
        (src::PLAY_PP_FC, as_num(num("/play/pp/fc"))),
        (src::PLAY_PP_MAX, as_num(num("/play/pp/maxAchievable"))),
        (src::PLAY_ACCURACY, as_num(num("/play/accuracy"))),
        (src::PLAY_SCORE, as_num(num("/play/score"))),
        (src::PLAY_COMBO, as_num(num("/play/combo/current"))),
        (src::PLAY_MAX_COMBO, as_num(num("/play/combo/max"))),
        (src::PLAY_GRADE, as_text(text("/play/rank/current"))),
        (src::PLAY_HITS_300, as_num(num("/play/hits/300"))),
        (src::PLAY_HITS_100, as_num(num("/play/hits/100"))),
        (src::PLAY_HITS_50, as_num(num("/play/hits/50"))),
        (src::PLAY_HITS_MISS, as_num(num("/play/hits/0"))),
        (
            src::PLAY_SLIDER_BREAKS,
            as_num(num("/play/hits/sliderBreaks")),
        ),
        (src::PLAY_UR, as_num(num("/play/unstableRate"))),
        (
            src::PLAY_HEALTH,
            as_num(num("/play/healthBar/normal").map(|h| (h / 100.0).clamp(0.0, 1.0))),
        ),
        (src::PLAY_MODS, as_text(mods_name.clone())),
        (src::PLAY_PLAYER, as_text(player.clone())),
        (
            src::PLAY_FAILED,
            as_num(
                root.pointer("/play/failed")
                    .and_then(|v| v.as_bool())
                    .map(f64::from),
            ),
        ),
        (src::PROFILE_NAME, as_text(profile_name.clone())),
        (
            src::PROFILE_RANK,
            as_num(num("/profile/globalRank").filter(|r| *r > 0.0)),
        ),
        (
            src::PROFILE_PP,
            as_num(num("/profile/pp").filter(|p| *p > 0.0)),
        ),
        (src::PROFILE_ACCURACY, as_num(num("/profile/accuracy"))),
        (src::PROFILE_PLAYCOUNT, as_num(num("/profile/playCount"))),
        (src::PROFILE_LEVEL, as_num(num("/profile/level"))),
        (
            src::PROFILE_COUNTRY,
            as_text(text("/profile/countryCode/name")),
        ),
        (src::SESSION_PLAYTIME, as_num(num("/session/playTime"))),
        (src::SESSION_PLAYCOUNT, as_num(num("/session/playCount"))),
        (
            src::GAME_STATE,
            as_text(state_name.as_deref().map(friendly_state)),
        ),
        (src::STATUS_OSU, SourceValue::Number(1.0)),
    ];

    let beatmap = BeatmapRef {
        title: title.clone().unwrap_or_default(),
        artist: artist.unwrap_or_default(),
        difficulty: difficulty.unwrap_or_default(),
        beatmap_id: root
            .pointer("/beatmap/id")
            .and_then(|v| v.as_i64())
            .filter(|id| *id > 0),
        checksum: text("/beatmap/checksum"),
        ruleset: text("/play/mode/name").or_else(|| text("/beatmap/mode/name")),
        mods: mods_name.clone(),
    };

    Some(GameplayTelemetry {
        // tosu state 2 = play
        is_playing: state_num == 2,
        title: title.unwrap_or_default(),
        live_time_ms: live.unwrap_or(0.0),
        values,
        beatmap,
        // tosu says failed as soon as HP reaches 0, NoFail or not, but with
        // NoFail the play goes on and so does the attempt
        failed: root
            .pointer("/play/failed")
            .and_then(|v| v.as_bool())
            .unwrap_or(false)
            && !mod_on("NF"),
        // A replay or spectating shows the other player's name in the play,
        // and the logged-in player's in the profile. Autoplay and Cinema press
        // the keys themselves and Relax taps for the player: none of those
        // presses are the player's either. (Autopilot leaves the tapping to
        // the player, so it counts.)
        other_player: match (&player, &profile_name) {
            (Some(player), Some(me)) => !player.trim().eq_ignore_ascii_case(me.trim()),
            _ => false,
        } || ["AT", "CN", "RX"].iter().any(|m| mod_on(m)),
        // tosu's results screen has its own rank; the play's is the fallback
        results_grade: (state_name.as_deref() == Some("resultScreen"))
            .then(|| text("/resultsScreen/rank").or_else(|| text("/play/rank/current")))
            .flatten(),
        clock,
    })
}

/// Whether a mods string such as "HDNFDT" (two-letter acronyms run together)
/// has the given mod
fn has_mod(mods: &str, acronym: &str) -> bool {
    mods.as_bytes()
        .chunks(2)
        .any(|m| m.eq_ignore_ascii_case(acronym.as_bytes()))
}

/// tosu state names ("selectPlay") as shown on the pad ("Song select")
fn friendly_state(name: &str) -> String {
    match name {
        "menu" => "Main menu",
        "play" => "Playing",
        "selectPlay" => "Song select",
        "resultScreen" => "Results",
        "edit" | "selectEdit" => "Editor",
        "multiplayerRooms" | "multiplayerRoom" | "multiplayerResultsscreen" => "Multiplayer",
        "lobby" => "Lobby",
        other => other,
    }
    .to_string()
}

// -----------------------------------------------------------------------------
// tosu process supervisor
// -----------------------------------------------------------------------------

/// Resolve the tosu binary: the one picked in the app's Settings (`custom`),
/// `$OPAD_TOSU_PATH`, `~/.local/opt/tosu/tosu`, `tosu` on `$PATH`, then the
/// bundled copy (§T-2).
///
/// The bundled copy is deliberately last: a tosu the user installed themselves
/// always wins, and §T-2 forbids us from updating or overwriting one we did
/// not install.
pub fn find_tosu(custom: Option<&Path>) -> Option<(PathBuf, TosuOrigin)> {
    if let Some(p) =
        custom.and_then(|p| usable_override(p.to_path_buf(), "The tosu picked in Settings"))
    {
        return Some((p, TosuOrigin::Custom));
    }
    let overridden = std::env::var_os("OPAD_TOSU_PATH");
    if let Some(p) = overridden.and_then(|p| usable_override(PathBuf::from(p), "$OPAD_TOSU_PATH")) {
        return Some((p, TosuOrigin::Environment));
    }
    let home_install = dirs::home_dir().map(|h| h.join(".local/opt/tosu").join(paths::TOSU_BINARY));
    if let Some(p) = home_install.filter(|p| p.is_file()) {
        return Some((p, TosuOrigin::HomeInstall));
    }
    let on_path = std::env::var_os("PATH").and_then(|path| {
        std::env::split_paths(&path)
            .map(|dir| dir.join(paths::TOSU_BINARY))
            .find(|p| p.is_file())
    });
    if let Some(p) = on_path {
        return Some((p, TosuOrigin::OnPath));
    }
    paths::bundled_tosu_binary()
        .ok()
        .filter(|p| p.is_file())
        .map(|p| (p, TosuOrigin::Bundled))
}

/// [`find_tosu`] with nothing picked in Settings
pub fn find_tosu_binary() -> Option<PathBuf> {
    find_tosu(None).map(|(p, _)| p)
}

/// Which tosu the daemon starts with `custom` picked, as the app shows it
pub fn tosu_source(custom: Option<&Path>) -> TosuSource {
    TosuSource {
        custom: custom.map(Path::to_path_buf),
        binary: find_tosu(custom),
    }
}

/// An override if it is a file. A stale one (tosu moved or uninstalled) is
/// named in a warning and then ignored, so it neither hides the other
/// candidates nor fails as if it were not set at all.
fn usable_override(p: PathBuf, what: &str) -> Option<PathBuf> {
    if p.is_file() {
        return Some(p);
    }
    warn!(
        "{what} is {}, which is not a file; looking for tosu elsewhere",
        p.display()
    );
    None
}

/// The tosu picked in the app's Settings, as `file` (`<data dir>/tosu_path`)
/// keeps it. The daemon owns the file; earlier apps wrote it themselves, and
/// their choice carries over.
pub fn load_custom_tosu_path(file: &Path) -> Option<PathBuf> {
    std::fs::read_to_string(file)
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
}

/// Remembers the tosu picked in Settings, or forgets it with `None`
pub fn save_custom_tosu_path(file: &Path, custom: Option<&Path>) -> std::io::Result<()> {
    match custom {
        Some(p) => {
            if let Some(dir) = file.parent() {
                std::fs::create_dir_all(dir)?;
            }
            std::fs::write(file, p.to_string_lossy().as_bytes())
        }
        None => match std::fs::remove_file(file) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
            _ => Ok(()),
        },
    }
}

/// Where [`load_custom_tosu_path`] keeps the choice
pub fn custom_tosu_path_file() -> Option<PathBuf> {
    paths::data_dir().ok().map(|d| d.join("tosu_path"))
}

/// Starts tosu for the GUI's "Start tosu" button, detached: it keeps running
/// after the GUI exits, in its own process group so closing the GUI's terminal
/// or session scope does not signal it. Output goes to the usual tosu log.
/// The daemon's supervisor ([`spawn_tosu_supervisor`]) is what normally runs
/// tosu; this is the manual path when no daemon is managing it.
pub fn launch_tosu_process(override_path: Option<&Path>) -> Result<(), String> {
    let bin = override_path
        .map(Path::to_path_buf)
        .or_else(find_tosu_binary)
        .ok_or_else(|| {
            "tosu executable not found (no bundled copy or system install)".to_string()
        })?;
    let log_path =
        paths::tosu_log_path().map_err(|e| format!("Cannot resolve tosu log path: {e}"))?;
    launch_detached(&bin, &log_path, &TosuDirs::for_bin(&bin))
}

fn launch_detached(bin: &Path, log_path: &Path, dirs: &TosuDirs) -> Result<(), String> {
    if let Some(dir) = log_path.parent() {
        std::fs::create_dir_all(dir)
            .map_err(|e| format!("Cannot create {}: {e}", dir.display()))?;
    }
    pin_tosu_settings(dirs);

    let log = std::fs::File::create(log_path)
        .map_err(|e| format!("Cannot open {}: {e}", log_path.display()))?;
    let log_err = log
        .try_clone()
        .map_err(|e| format!("Cannot open {}: {e}", log_path.display()))?;
    let mut cmd = std::process::Command::new(bin);
    cmd.envs(FORCED_SETTINGS.iter().copied())
        .stdin(Stdio::null())
        .stdout(log)
        .stderr(log_err);
    if let Some(dir) = bin.parent() {
        cmd.current_dir(dir);
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        cmd.process_group(0);
    }
    // The Child is dropped, not killed: std never kills on drop
    cmd.spawn()
        .map(|_| ())
        .map_err(|e| format!("Failed to launch tosu from {}: {e}", bin.display()))
}

/// Why tosu may be unable to read osu!'s memory on Linux, and what fixes it.
///
/// Yama (`/proc/sys/kernel/yama/ptrace_scope` > 0) lets a process read only its
/// own children's memory, and osu! is not tosu's child. A binary with
/// `cap_sys_ptrace` is exempt, but only a real executable can carry it: on the
/// AppImage the squashfs is mounted nosuid, which ignores file capabilities,
/// and where tosu is a script run by the system `node` the capability would
/// have to go on `node` itself, handing it to every Node program.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PtraceAccess {
    /// Not Linux, no Yama, or scope 0: nothing stands in the way
    Unrestricted,
    /// Yama is on, and the tosu binary carries cap_sys_ptrace
    Capable { scope: u32 },
    /// Yama is on and tosu cannot read osu!. `fix` is the command that helps.
    Blocked { scope: u32, fix: String },
    /// Yama is on, but whether tosu has the capability cannot be told
    /// (no `getcap`); `fix` is what to run if telemetry stays empty
    Unknown { scope: u32, fix: String },
}

/// Yama's ptrace scope, or None where there is no Yama (or not Linux)
pub fn yama_ptrace_scope() -> Option<u32> {
    std::fs::read_to_string("/proc/sys/kernel/yama/ptrace_scope")
        .ok()?
        .trim()
        .parse()
        .ok()
}

fn is_script(bin: &Path) -> bool {
    let mut head = [0u8; 2];
    std::fs::File::open(bin)
        .and_then(|mut f| std::io::Read::read_exact(&mut f, &mut head))
        .is_ok_and(|_| &head == b"#!")
}

/// Whether tosu can read osu!'s memory under Yama, and the fix when it cannot.
pub fn ptrace_access() -> PtraceAccess {
    let scope = match yama_ptrace_scope() {
        Some(s) if s > 0 => s,
        _ => return PtraceAccess::Unrestricted,
    };
    let scope_fix = "echo 0 | sudo tee /proc/sys/kernel/yama/ptrace_scope   \
                     (persist with kernel.yama.ptrace_scope = 0 in /etc/sysctl.d/10-ptrace.conf)"
        .to_string();
    if scope >= 3 {
        // No ptrace at all until reboot, capability or not
        return PtraceAccess::Blocked {
            scope,
            fix: "ptrace_scope 3 cannot be lowered until reboot; set 0 in /etc/sysctl.d and reboot"
                .into(),
        };
    }
    let Some(bin) = find_tosu_binary() else {
        return PtraceAccess::Blocked {
            scope,
            fix: scope_fix,
        };
    };
    if std::env::var_os("APPIMAGE").is_some() || is_script(&bin) {
        return PtraceAccess::Blocked {
            scope,
            fix: scope_fix,
        };
    }
    let setcap_fix = format!("sudo setcap cap_sys_ptrace=eip {}", bin.display());
    match std::process::Command::new("getcap").arg(&bin).output() {
        Ok(out) if String::from_utf8_lossy(&out.stdout).contains("cap_sys_ptrace") => {
            PtraceAccess::Capable { scope }
        }
        Ok(_) => PtraceAccess::Blocked {
            scope,
            fix: setcap_fix,
        },
        Err(_) => PtraceAccess::Unknown {
            scope,
            fix: setcap_fix,
        },
    }
}

/// Stops and restarts the supervised tosu.
///
/// Swapping the binary needs it held down: on Windows the file cannot be
/// replaced while it is running, and on every platform a tosu started from the
/// old inode would keep running after the swap and hide the update (§U-1).
#[derive(Clone, Debug)]
pub struct TosuSupervisor {
    paused: Arc<watch::Sender<bool>>,
    /// True while the supervisor has no tosu child: not yet launched, exited,
    /// or killed and reaped. `pause()` waits on it.
    stopped: Arc<watch::Sender<bool>>,
    /// The tosu picked in the app's Settings. A change restarts tosu with it.
    custom: Arc<watch::Sender<Option<PathBuf>>>,
    /// Counts [`TosuSupervisor::restart`] calls. A change restarts tosu.
    restarts: Arc<watch::Sender<u64>>,
}

impl Default for TosuSupervisor {
    fn default() -> Self {
        Self {
            paused: Arc::new(watch::channel(false).0),
            stopped: Arc::new(watch::channel(true).0),
            custom: Arc::new(watch::channel(None).0),
            restarts: Arc::new(watch::channel(0).0),
        }
    }
}

impl TosuSupervisor {
    /// Kills the running tosu and stops the supervisor relaunching it.
    ///
    /// Returns once the child is actually gone (killed and reaped), so the
    /// caller may replace the binary immediately afterwards. A child that
    /// somehow outlives [`PAUSE_TIMEOUT`] is logged and not waited on further.
    pub async fn pause(&self) {
        self.paused.send_replace(true);
        let mut stopped = self.stopped.subscribe();
        if tokio::time::timeout(PAUSE_TIMEOUT, stopped.wait_for(|s| *s))
            .await
            .is_err()
        {
            warn!(
                "tosu did not stop within {:?} of being paused; the update continues anyway",
                PAUSE_TIMEOUT
            );
        }
    }

    pub fn resume(&self) {
        self.paused.send_replace(false);
    }

    pub fn is_paused(&self) -> bool {
        *self.paused.borrow()
    }

    /// The tosu picked in Settings, if any
    pub fn custom(&self) -> Option<PathBuf> {
        self.custom.borrow().clone()
    }

    /// Runs `custom` (or, with `None`, the tosu found the usual way) from now
    /// on: a tosu this supervisor started is stopped and the new one started
    /// at once. The same choice again changes nothing.
    pub fn set_custom(&self, custom: Option<PathBuf>) {
        self.custom.send_if_modified(|c| {
            let changed = *c != custom;
            *c = custom;
            changed
        });
    }

    /// Stops the tosu this supervisor started and starts it again at once.
    /// With none running (paused, or a tosu the user started is in its
    /// place) it does nothing.
    pub fn restart(&self) {
        self.restarts.send_modify(|n| *n += 1);
    }
}

/// How long `pause()` waits for tosu to die before giving up on it
const PAUSE_TIMEOUT: Duration = Duration::from_secs(10);

/// Removes terminal escape sequences from a tosu log line: CSI (`ESC [`
/// parameters, intermediates, then a final byte in `0x40..=0x7E`), OSC
/// (`ESC ]` up to `BEL` or `ESC \`, e.g. a window title or hyperlink), and
/// the short `ESC` + intermediates + final forms such as `ESC ( B`.
pub fn strip_ansi(s: &str) -> String {
    enum State {
        Text,
        Esc,
        EscIntermediate,
        Csi,
        Osc,
        OscEsc,
    }
    let mut out = String::with_capacity(s.len());
    let mut state = State::Text;
    for c in s.chars() {
        state = match state {
            State::Text if c == '\x1b' => State::Esc,
            State::Text => {
                out.push(c);
                State::Text
            }
            State::Esc => match c {
                '[' => State::Csi,
                ']' => State::Osc,
                '\x20'..='\x2f' => State::EscIntermediate,
                _ => State::Text,
            },
            State::EscIntermediate => match c {
                '\x20'..='\x2f' => State::EscIntermediate,
                _ => State::Text,
            },
            State::Csi => match c {
                '\x40'..='\x7e' => State::Text,
                _ => State::Csi,
            },
            State::Osc => match c {
                '\x07' => State::Text,
                '\x1b' => State::OscEsc,
                _ => State::Osc,
            },
            State::OscEsc => match c {
                '\\' => State::Text,
                _ => State::Osc,
            },
        };
    }
    out
}

pub type LogLineCallback = Arc<dyn Fn(&str) + Send + Sync>;

/// Keeps a tosu process running for as long as the daemon runs.
///
/// Does nothing while something already listens on tosu's port (e.g. a tosu the
/// user started by hand). Otherwise launches tosu and restarts it with backoff
/// if it exits. The child is killed when the daemon exits.
pub fn spawn_tosu_supervisor(
    endpoint: String,
    log_path: PathBuf,
    line_cb: Option<LogLineCallback>,
    custom: Option<PathBuf>,
) -> TosuSupervisor {
    let supervisor = TosuSupervisor::default();
    supervisor.set_custom(custom);
    let addr = endpoint_socket_addr(&normalize_endpoint(&endpoint));
    let picked = supervisor.clone();
    tokio::spawn(supervise(
        supervisor.clone(),
        addr,
        move || find_tosu(picked.custom().as_deref()).map(|(bin, _)| bin),
        move |bin| launch_tosu(bin, &log_path, line_cb.clone()),
    ));
    supervisor
}

/// [`spawn_tosu_supervisor`] with the binary lookup and the launch passed in,
/// so the daemon's own tests can supervise a stand-in tosu in a temp dir.
/// `addr` is the `host:port` tosu would listen on.
#[doc(hidden)]
pub fn spawn_supervisor_with(
    addr: String,
    find_bin: impl Fn() -> Option<PathBuf> + Send + 'static,
    launch: impl Fn(&Path) -> std::io::Result<tokio::process::Child> + Send + 'static,
) -> TosuSupervisor {
    let supervisor = TosuSupervisor::default();
    tokio::spawn(supervise(supervisor.clone(), addr, find_bin, launch));
    supervisor
}

const INITIAL_BACKOFF: Duration = Duration::from_secs(5);

async fn until_paused(paused: &mut watch::Receiver<bool>) {
    let _ = paused.wait_for(|p| *p).await;
}

/// Wakes when another tosu is picked in Settings. The sender lives in the
/// supervisor this loop holds, so it never closes while the loop runs.
async fn until_new_custom(custom: &mut watch::Receiver<Option<PathBuf>>) {
    if custom.changed().await.is_err() {
        std::future::pending::<()>().await;
    }
}

/// Wakes when [`TosuSupervisor::restart`] is called
async fn until_restart(restarts: &mut watch::Receiver<u64>) {
    if restarts.changed().await.is_err() {
        std::future::pending::<()>().await;
    }
}

/// The supervisor loop, with the binary lookup and the launch passed in so a
/// test can run it on a stand-in child
async fn supervise(
    supervisor: TosuSupervisor,
    addr: String,
    find_bin: impl Fn() -> Option<PathBuf>,
    launch: impl Fn(&Path) -> std::io::Result<tokio::process::Child>,
) {
    let mut paused = supervisor.paused.subscribe();
    let mut custom = supervisor.custom.subscribe();
    let mut restarts = supervisor.restarts.subscribe();
    let mut backoff = INITIAL_BACKOFF;
    let mut warned_missing = false;

    loop {
        if *paused.borrow_and_update() {
            // Wakes on resume() rather than polling. A pause is not a crash,
            // so whatever the backoff had grown to starts over.
            if paused.wait_for(|p| !*p).await.is_err() {
                return;
            }
            backoff = INITIAL_BACKOFF;
        }

        if TcpStream::connect(&addr).await.is_ok() {
            tokio::time::sleep(Duration::from_secs(5)).await;
            continue;
        }

        custom.mark_unchanged();
        let Some(bin) = find_bin() else {
            if !warned_missing {
                warn!(
                    "tosu binary not found: none picked in Settings or at $OPAD_TOSU_PATH, in ~/.local/opt/tosu, on $PATH, or bundled"
                );
                warned_missing = true;
            }
            tokio::select! {
                _ = tokio::time::sleep(Duration::from_secs(30)) => {}
                _ = until_new_custom(&mut custom) => {}
            }
            continue;
        };
        warned_missing = false;

        // Marked running *before* the pause flag is read again, so a pause()
        // landing now either stops this launch or waits for its child
        supervisor.stopped.send_replace(false);
        if *paused.borrow_and_update() {
            supervisor.stopped.send_replace(true);
            continue;
        }

        // A restart asked for while nothing ran has nothing to restart
        restarts.mark_unchanged();
        match launch(&bin) {
            Ok(mut child) => {
                info!(
                    "Launched tosu (pid {:?}) from {}",
                    child.id(),
                    bin.display()
                );
                let started = Instant::now();
                let stopped_on_purpose = tokio::select! {
                    result = child.wait() => {
                        match result {
                            Ok(status) => warn!("tosu exited with {}", status),
                            Err(e) => warn!("Failed waiting for tosu: {}", e),
                        }
                        false
                    }
                    _ = until_paused(&mut paused) => {
                        // Killed and reaped before pause() is told, freeing
                        // the binary for a swap (§U-1)
                        info!("Stopping tosu for an update");
                        if let Err(e) = child.kill().await {
                            warn!("Failed to stop tosu: {}", e);
                        }
                        true
                    }
                    _ = until_new_custom(&mut custom) => {
                        info!("Another tosu was picked in Settings; restarting tosu");
                        if let Err(e) = child.kill().await {
                            warn!("Failed to stop tosu: {}", e);
                        }
                        true
                    }
                    _ = until_restart(&mut restarts) => {
                        info!("Restarting tosu");
                        if let Err(e) = child.kill().await {
                            warn!("Failed to stop tosu: {}", e);
                        }
                        true
                    }
                };
                supervisor.stopped.send_replace(true);
                if stopped_on_purpose {
                    backoff = INITIAL_BACKOFF;
                    continue;
                }
                backoff = if started.elapsed() > Duration::from_secs(60) {
                    INITIAL_BACKOFF
                } else {
                    (backoff * 2).min(Duration::from_secs(60))
                };
            }
            Err(e) => {
                supervisor.stopped.send_replace(true);
                warn!("Failed to launch tosu from {}: {}", bin.display(), e);
            }
        }
        // A pause during the backoff needs no waiting: nothing is running.
        // Another tosu picked in Settings is tried at once.
        tokio::select! {
            _ = tokio::time::sleep(backoff) => {}
            _ = until_paused(&mut paused) => {}
            _ = until_new_custom(&mut custom) => backoff = INITIAL_BACKOFF,
        }
    }
}

/// The directories tosu writes to, resolved once so tests can point every one
/// of them into a temp dir instead of the developer's real home (D8-02).
#[derive(Debug, Clone)]
struct TosuDirs {
    /// Directories OPad marks as its own if it is the one creating them
    claim: Vec<PathBuf>,
    /// Where tosu reads its `tosu.env`
    config: Option<PathBuf>,
}

impl TosuDirs {
    /// On Linux tosu uses `$XDG_CONFIG_HOME/tosu`, `$XDG_DATA_HOME/tosu` and
    /// `$XDG_CACHE_HOME/tosu`; elsewhere it keeps `tosu.env` next to the
    /// binary (tosu's `getConfigPath`) and OPad claims nothing.
    fn for_bin(bin: &Path) -> Self {
        if cfg!(target_os = "linux") {
            let tosu = |d: Option<PathBuf>| d.map(|d| d.join("tosu"));
            let config = tosu(dirs::config_dir());
            let claim = [
                config.clone(),
                tosu(dirs::data_dir()),
                tosu(dirs::cache_dir()),
            ]
            .into_iter()
            .flatten()
            .collect();
            Self { claim, config }
        } else {
            Self {
                claim: Vec::new(),
                config: bin.parent().map(Path::to_path_buf),
            }
        }
    }
}

/// tosu.env settings OPad always overrides. tosu's own updater stays off: it
/// would replace the bundled tosu with upstream's build, which skips OPad's
/// signed feed and needs a newer glibc, and a tosu that restarts itself to
/// update looks like a crash to the supervisor. The dashboard is not opened
/// in a browser at every start.
const FORCED_SETTINGS: &[(&str, &str)] = &[
    ("ENABLE_AUTOUPDATE", "false"),
    ("OPEN_DASHBOARD_ON_STARTUP", "false"),
];

/// Writes FORCED_SETTINGS into tosu.env, keeping every other line. tosu.env
/// wins over environment variables, so the file is what has to say it.
fn pin_tosu_settings(dirs: &TosuDirs) {
    for dir in &dirs.claim {
        claim_if_new(dir);
    }
    let Some(dir) = &dirs.config else {
        return;
    };
    let _ = std::fs::create_dir_all(dir);
    let env_file = dir.join("tosu.env");
    let content = std::fs::read_to_string(&env_file).unwrap_or_default();
    let updated = with_forced_settings(&content);
    if updated != content {
        // Beside it, then renamed over it: tosu or the user never reads a
        // half-written file (D8-16)
        let tmp = dir.join("tosu.env.opad-tmp");
        if std::fs::write(&tmp, updated).is_ok() && std::fs::rename(&tmp, &env_file).is_err() {
            let _ = std::fs::remove_file(&tmp);
        }
    }
}

/// Marks a tosu directory as OPad's when OPad is the one creating it, before
/// tosu first runs. On Linux tosu keeps its settings, overlays and cache in
/// ~/.config/tosu, ~/.local/share/tosu and ~/.cache/tosu, which a tosu the
/// user installed themselves shares: uninstalling OPad deletes only the
/// directories that carry this marker (packaging/linux/uninstall-cleanup.sh).
pub const OWNED_MARKER: &str = ".created-by-opad";

fn claim_if_new(dir: &Path) {
    if dir.exists() {
        return;
    }
    if std::fs::create_dir_all(dir).is_ok() {
        let _ = std::fs::write(
            dir.join(OWNED_MARKER),
            "Created by OPad for its bundled tosu; uninstalling OPad deletes this directory.\n",
        );
    }
}

fn with_forced_settings(content: &str) -> String {
    // A file written on Windows keeps its CRLF (D8-16)
    let eol = if content.contains("\r\n") {
        "\r\n"
    } else {
        "\n"
    };
    let mut lines: Vec<String> = content.lines().map(str::to_string).collect();
    for (key, value) in FORCED_SETTINGS {
        let wanted = format!("{key}={value}");
        let prefix = format!("{key}=");
        match lines
            .iter_mut()
            .find(|l| l.trim_start().starts_with(&prefix))
        {
            Some(line) => *line = wanted,
            None => lines.push(wanted),
        }
    }
    let mut out = lines.join(eol);
    out.push_str(eol);
    out
}

/// Hands each line of one of tosu's output streams to `cb` (ANSI stripped)
/// and appends it to the log file as it came
async fn pump_lines(
    reader: impl tokio::io::AsyncRead + Unpin,
    cb: LogLineCallback,
    log_file: Arc<std::sync::Mutex<Option<std::fs::File>>>,
) {
    use tokio::io::AsyncBufReadExt;
    let mut lines = tokio::io::BufReader::new(reader).lines();
    while let Ok(Some(line)) = lines.next_line().await {
        let clean = strip_ansi(&line);
        cb(&clean);
        if let Ok(mut guard) = log_file.lock() {
            if let Some(f) = guard.as_mut() {
                use std::io::Write;
                let _ = writeln!(f, "{}", line);
            }
        }
    }
}

fn launch_tosu(
    bin: &Path,
    log_path: &Path,
    line_cb: Option<LogLineCallback>,
) -> std::io::Result<tokio::process::Child> {
    if let Some(dir) = log_path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    pin_tosu_settings(&TosuDirs::for_bin(bin));

    let mut cmd = tokio::process::Command::new(bin);
    cmd.envs(FORCED_SETTINGS.iter().copied());
    cmd.stdin(Stdio::null());
    if let Some(dir) = bin.parent() {
        cmd.current_dir(dir);
    }
    #[cfg(windows)]
    cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW: run tosu headlessly without console window

    if let Some(cb) = line_cb {
        cmd.stdout(Stdio::piped()).stderr(Stdio::piped());
        let mut child = cmd.kill_on_drop(true).spawn()?;
        let stdout = child.stdout.take();
        let stderr = child.stderr.take();
        let log_file = Arc::new(std::sync::Mutex::new(
            // Started over at each launch, as the other launch paths do, so
            // a daemon running for months does not grow it without end (D8-03)
            std::fs::File::create(log_path).ok(),
        ));

        if let Some(p) = stdout {
            tokio::spawn(pump_lines(p, cb.clone(), log_file.clone()));
        }
        if let Some(p) = stderr {
            tokio::spawn(pump_lines(p, cb, log_file));
        }
        Ok(child)
    } else {
        let log = std::fs::File::create(log_path)?;
        cmd.stdout(log.try_clone()?).stderr(log).kill_on_drop(true);
        cmd.spawn()
    }
}

/// "ws://127.0.0.1:24050/websocket/v2" -> "127.0.0.1:24050"
fn endpoint_socket_addr(endpoint: &str) -> String {
    let without_scheme = endpoint
        .split_once("://")
        .map_or(endpoint, |(_, rest)| rest);
    let authority = without_scheme.split('/').next().unwrap_or(without_scheme);
    if authority.contains(':') {
        authority.to_string()
    } else {
        format!("{}:80", authority)
    }
}

#[cfg(test)]
mod tests {

    #[test]
    fn only_a_directory_opad_creates_is_marked_as_its_own() {
        let root = std::env::temp_dir().join(format!("opad-claim-{}", std::process::id()));
        let fresh = root.join("fresh/tosu");
        let theirs = root.join("theirs/tosu");
        std::fs::create_dir_all(&theirs).unwrap();
        claim_if_new(&fresh);
        claim_if_new(&theirs);
        assert!(fresh.join(OWNED_MARKER).is_file());
        assert!(
            !theirs.join(OWNED_MARKER).exists(),
            "a tosu install of the user's own"
        );
        let _ = std::fs::remove_dir_all(root);
    }

    /// D8-16: a tosu.env written on Windows keeps its CRLF line ends
    #[test]
    fn forced_settings_keep_crlf_line_ends() {
        let before = "DEBUG_LOG=false\r\nENABLE_AUTOUPDATE=true\r\n";
        assert_eq!(
            with_forced_settings(before),
            "DEBUG_LOG=false\r\nENABLE_AUTOUPDATE=false\r\nOPEN_DASHBOARD_ON_STARTUP=false\r\n"
        );
    }

    #[test]
    fn forced_settings_override_tosu_env_and_keep_the_rest() {
        let before = "DEBUG_LOG=false\nENABLE_AUTOUPDATE=true\nOPEN_DASHBOARD_ON_STARTUP=true\nSERVER_PORT=24050\n";
        let after = with_forced_settings(before);
        assert_eq!(
            after,
            "DEBUG_LOG=false\nENABLE_AUTOUPDATE=false\nOPEN_DASHBOARD_ON_STARTUP=false\nSERVER_PORT=24050\n"
        );
        assert_eq!(with_forced_settings(&after), after);
        assert_eq!(
            with_forced_settings(""),
            "ENABLE_AUTOUPDATE=false\nOPEN_DASHBOARD_ON_STARTUP=false\n"
        );
    }

    use super::*;

    #[test]
    fn a_missing_tosu_override_falls_through() {
        let dir = tempfile::tempdir().unwrap();
        let present = dir.path().join("tosu");
        std::fs::write(&present, b"").unwrap();
        assert_eq!(usable_override(present.clone(), "test"), Some(present));
        assert_eq!(
            usable_override(dir.path().join("uninstalled"), "test"),
            None
        );
        assert_eq!(usable_override(dir.path().to_path_buf(), "test"), None);
    }

    #[test]
    fn escape_sequences_are_stripped_whole() {
        // chalk colours and bold
        assert_eq!(strip_ansi("\x1b[31mred\x1b[39m plain"), "red plain");
        assert_eq!(strip_ansi("\x1b[1;38;5;208m[tosu]\x1b[0m ok"), "[tosu] ok");
        // ora: hide cursor, clear line, column 1, show cursor
        assert_eq!(
            strip_ansi("\x1b[?25l\x1b[2K\x1b[1G⠋ Loading\x1b[?25h"),
            "⠋ Loading"
        );
        // OSC window title ended by BEL: nothing of it leaks
        assert_eq!(
            strip_ansi("\x1b]0;tosu v4\x07Server started"),
            "Server started"
        );
        // OSC 8 hyperlink ended by ST (ESC \)
        assert_eq!(
            strip_ansi("see \x1b]8;;https://tosu.app\x1b\\docs\x1b]8;;\x1b\\ now"),
            "see docs now"
        );
        // Charset selection: ESC + intermediate + final
        assert_eq!(strip_ansi("\x1b(Bplain"), "plain");
        assert_eq!(strip_ansi("no escapes"), "no escapes");
    }

    // Trimmed from a real tosu v4.26.2 /websocket/v2 frame with osu!lazer playing
    const PLAYING_FRAME: &str = r#"{
        "state": { "number": 2, "name": "play" },
        "beatmap": {
            "time": { "live": 89152, "firstObject": 792, "lastObject": 177513, "mp3Length": 182238 },
            "artist": "takehirotei",
            "title": "Haiboku no Altra Vita",
            "version": "Expert",
            "stats": { "stars": { "live": 3.9, "total": 5.51 } }
        },
        "play": {
            "pp": { "current": 143.7, "fc": 220.09 },
            "accuracy": 97.4, "combo": { "current": 70, "max": 80 }, "rank": { "current": "A" },
            "hits": { "0": 1, "50": 0, "100": 16, "300": 85 }, "mods": { "name": "" }
        },
        "profile": { "name": "osu!player", "globalRank": 12345, "pp": 4321.0 }
    }"#;

    #[test]
    fn the_results_screen_reports_its_rank() {
        let results = r#"{
            "state": { "number": 7, "name": "resultScreen" },
            "play": { "rank": { "current": "A" } },
            "resultsScreen": { "rank": "SH" }
        }"#;
        let t = parse_tosu_v2_json(results).unwrap();
        assert_eq!(t.results_grade.as_deref(), Some("SH"));
        assert!(!t.is_playing);

        // Without resultsScreen, the play's rank
        let fallback = r#"{
            "state": { "number": 7, "name": "resultScreen" },
            "play": { "rank": { "current": "B" } }
        }"#;
        let t = parse_tosu_v2_json(fallback).unwrap();
        assert_eq!(t.results_grade.as_deref(), Some("B"));

        // Any other screen has none
        let t = parse_tosu_v2_json(PLAYING_FRAME).unwrap();
        assert_eq!(t.results_grade, None);
    }

    fn value(t: &GameplayTelemetry, source: u8) -> &SourceValue {
        &t.values
            .iter()
            .find(|(s, _)| *s == source)
            .expect("source present")
            .1
    }

    /// tosu answers this before osu! is read: not a state frame, so nothing
    #[test]
    fn a_not_ready_frame_is_no_telemetry() {
        assert!(parse_tosu_v2_json(r#"{"error":"not_ready"}"#).is_none());
        assert!(parse_tosu_v2_json("not json").is_none());
    }

    #[test]
    fn test_parse_tosu_v2_playing() {
        let parsed = parse_tosu_v2_json(PLAYING_FRAME).expect("valid parse");
        assert!(parsed.is_playing);
        assert_eq!(parsed.title, "Haiboku no Altra Vita");
        assert_eq!(
            value(&parsed, src::MAP_ARTIST),
            &SourceValue::Text("takehirotei".into())
        );
        assert_eq!(
            value(&parsed, src::MAP_DIFFICULTY),
            &SourceValue::Text("Expert".into())
        );
        assert_eq!(value(&parsed, src::MAP_STARS), &SourceValue::Number(5.51));
        assert_eq!(value(&parsed, src::PLAY_PP), &SourceValue::Number(143.7));
        assert_eq!(
            value(&parsed, src::PLAY_GRADE),
            &SourceValue::Text("A".into())
        );
        assert_eq!(
            value(&parsed, src::PLAY_HITS_MISS),
            &SourceValue::Number(1.0)
        );
        assert_eq!(value(&parsed, src::PLAY_MODS), &SourceValue::Clear);
        assert_eq!(
            value(&parsed, src::PROFILE_NAME),
            &SourceValue::Text("osu!player".into())
        );
        assert_eq!(
            value(&parsed, src::GAME_STATE),
            &SourceValue::Text("Playing".into())
        );
        match value(&parsed, src::MAP_PROGRESS) {
            SourceValue::Number(p) => assert!((p - 0.5).abs() < 0.01),
            other => panic!("progress: {:?}", other),
        }
    }

    #[test]
    fn beatmap_details_are_kept_for_the_tap_history() {
        let frame = r#"{
            "state": { "number": 2, "name": "play" },
            "beatmap": { "id": 4242, "checksum": "d41d8cd98f00b204e9800998ecf8427e",
                         "title": "T", "artist": "A", "version": "Insane",
                         "mode": { "number": 0, "name": "osu" } },
            "play": { "mods": { "name": "HDDT" }, "failed": true }
        }"#;
        let parsed = parse_tosu_v2_json(frame).unwrap();
        assert!(parsed.failed);
        assert_eq!(parsed.beatmap.beatmap_id, Some(4242));
        assert_eq!(
            parsed.beatmap.checksum.as_deref(),
            Some("d41d8cd98f00b204e9800998ecf8427e")
        );
        assert_eq!(parsed.beatmap.ruleset.as_deref(), Some("osu"));
        assert_eq!(parsed.beatmap.mods.as_deref(), Some("HDDT"));
        assert_eq!(parsed.beatmap.difficulty, "Insane");
        assert!(!parse_tosu_v2_json(PLAYING_FRAME).unwrap().failed);
        let clock = parse_tosu_v2_json(PLAYING_FRAME).unwrap().clock.unwrap();
        assert_eq!(
            (
                clock.live_ms,
                clock.first_object_ms,
                clock.last_object_ms,
                clock.rate
            ),
            (89152.0, 792.0, 177513.0, 1.0)
        );
        let dt = r#"{ "state": { "number": 2 },
            "beatmap": { "time": { "live": 5000, "firstObject": 1000, "lastObject": 9000 } },
            "play": { "mods": { "name": "DT", "rate": 1.5 } } }"#;
        assert_eq!(parse_tosu_v2_json(dt).unwrap().clock.unwrap().rate, 1.5);
    }

    #[test]
    fn a_no_fail_play_at_zero_hp_has_not_failed() {
        // What tosu sends on a NoFail play that ran out of HP: the song goes on
        let frame = |mods: &str| {
            format!(
                r#"{{ "state": {{ "number": 2, "name": "play" }},
                      "play": {{ "failed": true, "healthBar": {{ "normal": 0 }},
                                 "mods": {{ "name": "{mods}" }} }} }}"#
            )
        };
        assert!(!parse_tosu_v2_json(&frame("NF")).unwrap().failed);
        assert!(!parse_tosu_v2_json(&frame("HDNFDT")).unwrap().failed);
        assert!(parse_tosu_v2_json(&frame("HD")).unwrap().failed);
        assert!(parse_tosu_v2_json(&frame("")).unwrap().failed);
        // "N" + "F" across two mods is not NoFail
        assert!(parse_tosu_v2_json(&frame("HNFD")).unwrap().failed);
    }

    #[test]
    fn someone_elses_replay_is_another_player() {
        let frame = |player: &str| {
            format!(
                r#"{{ "state": {{ "number": 2, "name": "play" }},
                      "play": {{ "playerName": "{player}" }},
                      "profile": {{ "name": "Paella" }} }}"#
            )
        };
        assert!(parse_tosu_v2_json(&frame("mrekk")).unwrap().other_player);
        assert!(!parse_tosu_v2_json(&frame("Paella")).unwrap().other_player);
        assert!(!parse_tosu_v2_json(&frame("paella ")).unwrap().other_player);
        // No name (lazer before the play loads, or offline): assume it is yours
        assert!(!parse_tosu_v2_json(&frame("")).unwrap().other_player);
    }

    /// D8-06: lazer acronyms are not all two letters ("SV2", "10K"); with the
    /// array tosu sends, NoFail after SV2 is still NoFail
    #[test]
    fn mods_are_read_from_the_acronym_array() {
        let frame = r#"{ "state": { "number": 2, "name": "play" },
            "play": { "failed": true, "mods": { "name": "SV2NF",
                "array": [ { "acronym": "SV2" }, { "acronym": "NF" } ] } } }"#;
        assert!(!parse_tosu_v2_json(frame).unwrap().failed);
        let relax = r#"{ "state": { "number": 2, "name": "play" },
            "play": { "mods": { "name": "10KRX",
                "array": [ { "acronym": "10K" }, { "acronym": "RX" } ] } } }"#;
        assert!(parse_tosu_v2_json(relax).unwrap().other_player);
    }

    #[test]
    fn autoplay_cinema_and_relax_presses_are_not_the_players() {
        let frame = |mods: &str| {
            format!(
                r#"{{ "state": {{ "number": 2, "name": "play" }},
                      "play": {{ "playerName": "Paella", "mods": {{ "name": "{mods}" }} }},
                      "profile": {{ "name": "Paella" }} }}"#
            )
        };
        for mods in ["AT", "HDAT", "CN", "RX", "DTRX"] {
            assert!(
                parse_tosu_v2_json(&frame(mods)).unwrap().other_player,
                "{mods}"
            );
        }
        for mods in ["", "AP", "HDDT", "NF"] {
            assert!(
                !parse_tosu_v2_json(&frame(mods)).unwrap().other_player,
                "{mods}"
            );
        }
    }

    #[test]
    fn precise_key_counters() {
        // Shape of tosu's /websocket/v2/precise frame
        let frame = r#"{ "currentTime": 1234,
            "keys": { "k1": { "isPressed": false, "count": 19 },
                      "k2": { "isPressed": true, "count": 20 },
                      "m1": { "isPressed": false, "count": 0 },
                      "m2": { "isPressed": false, "count": 0 } },
            "hitErrors": [] }"#;
        assert_eq!(parse_precise_keys(frame), Some((19, 20)));
        assert_eq!(parse_precise_keys(r#"{ "keys": {} }"#), None);
        assert_eq!(parse_precise_keys("not json"), None);
        assert_eq!(
            precise_endpoint(DEFAULT_TOSU_ENDPOINT).as_deref(),
            Some("ws://127.0.0.1:24050/websocket/v2/precise")
        );
        assert_eq!(precise_endpoint("ws://127.0.0.1:24050/custom"), None);
    }

    #[test]
    fn test_parse_tosu_v2_menu() {
        let sample = r#"{ "state": { "number": 5, "name": "selectPlay" }, "beatmap": { "title": "Song Select" } }"#;
        let parsed = parse_tosu_v2_json(sample).expect("valid parse");
        assert!(!parsed.is_playing);
        assert_eq!(parsed.title, "Song Select");
        assert_eq!(
            value(&parsed, src::GAME_STATE),
            &SourceValue::Text("Song select".into())
        );
        assert_eq!(value(&parsed, src::MAP_PROGRESS), &SourceValue::Clear);
    }

    #[test]
    fn test_rejects_legacy_v1_frame() {
        let v1 = r#"{ "menu": { "state": 2, "bm": { "metadata": { "title": "x" } } }, "gameplay": { "pp": { "current": 1 } } }"#;
        assert!(parse_tosu_v2_json(v1).is_none());
    }

    #[test]
    fn test_endpoint_helpers() {
        assert_eq!(
            normalize_endpoint("ws://127.0.0.1:24050/ws"),
            DEFAULT_TOSU_ENDPOINT
        );
        assert_eq!(
            normalize_endpoint(DEFAULT_TOSU_ENDPOINT),
            DEFAULT_TOSU_ENDPOINT
        );
        assert_eq!(
            endpoint_socket_addr(DEFAULT_TOSU_ENDPOINT),
            "127.0.0.1:24050"
        );
    }

    /// D8-01: osu! closing mid-map leaves tosu connected and silent. Three
    /// seconds without a state frame must end the map; a frame after that
    /// takes over again.
    #[tokio::test(start_paused = true)]
    async fn a_silent_tosu_means_osu_is_gone() {
        use tokio_tungstenite::tungstenite::Message;
        let (msg_tx, msg_rx) = tokio::sync::mpsc::unbounded_channel::<Result<Message, String>>();
        let stream = Box::pin(futures_util::stream::unfold(msg_rx, |mut rx| async {
            rx.recv().await.map(|m| (m, rx))
        }));
        let (tx, mut rx) = broadcast::channel(8);
        let pump = tokio::spawn(async move {
            pump_v2_frames(stream, &tx, Duration::from_secs(3)).await;
        });
        let playing = r#"{"state":{"number":2},"beatmap":{"title":"x"}}"#;

        msg_tx.send(Ok(Message::text(playing))).unwrap();
        assert!(rx.recv().await.unwrap().is_playing);
        // Something that is not a state frame does not count as osu! alive
        tokio::time::sleep(Duration::from_secs(2)).await;
        msg_tx
            .send(Ok(Message::text(r#"{"error":"not_ready"}"#)))
            .unwrap();
        let gone = tokio::time::timeout(Duration::from_secs(5), rx.recv())
            .await
            .expect("osu! never counted as gone")
            .unwrap();
        assert!(!gone.is_playing);
        assert!(gone
            .values
            .contains(&(src::STATUS_OSU, SourceValue::Number(0.0))));
        // Sent once, not every three seconds
        tokio::time::sleep(Duration::from_secs(10)).await;
        assert!(rx.try_recv().is_err());

        msg_tx.send(Ok(Message::text(playing))).unwrap();
        assert!(rx.recv().await.unwrap().is_playing);
        drop(msg_tx);
        pump.await.unwrap();
    }

    /// D8-02: pinning claims and writes only the directories it is given,
    /// never the developer's real tosu dirs
    #[test]
    fn pinning_touches_only_the_given_tosu_dirs() {
        let root = tempfile::tempdir().unwrap();
        let dirs = TosuDirs {
            claim: vec![
                root.path().join("data/tosu"),
                root.path().join("cache/tosu"),
            ],
            config: Some(root.path().join("config/tosu")),
        };
        pin_tosu_settings(&dirs);

        for claimed in &dirs.claim {
            assert!(
                claimed.join(OWNED_MARKER).is_file(),
                "{}",
                claimed.display()
            );
        }
        let env = std::fs::read_to_string(root.path().join("config/tosu/tosu.env")).unwrap();
        assert!(env.contains("ENABLE_AUTOUPDATE=false"));
        let mut created: Vec<_> = std::fs::read_dir(root.path())
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect();
        created.sort();
        assert_eq!(created, ["cache", "config", "data"]);
    }

    /// The GUI's "Start tosu" used to drop a kill_on_drop child, which killed
    /// tosu the moment it was launched. A stand-in tosu that writes a file
    /// after a short sleep must get to write it.
    #[cfg(unix)]
    #[test]
    fn a_manually_launched_tosu_outlives_the_launch_call() {
        use std::os::unix::fs::PermissionsExt;
        let root = tempfile::tempdir().unwrap();
        let dir = root.path();
        // Every path tosu could write to is inside the temp dir (D8-02)
        let dirs = TosuDirs {
            claim: vec![dir.join("data/tosu"), dir.join("cache/tosu")],
            config: Some(dir.join("config/tosu")),
        };
        let log_path = dir.join("state/tosu.log");
        let marker = dir.join("still-running");
        let bin = dir.join("tosu");
        std::fs::write(
            &bin,
            format!("#!/bin/sh\nsleep 0.3\ntouch '{}'\n", marker.display()),
        )
        .unwrap();
        std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();

        launch_detached(&bin, &log_path, &dirs).unwrap();
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        while !marker.exists() && std::time::Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(50));
        }
        assert!(
            marker.exists(),
            "tosu was killed when the launcher returned"
        );
    }

    /// D4-01: the tosu picked in the app replaces the running one at once, and
    /// going back to none does the same
    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn a_new_custom_tosu_replaces_the_running_one() {
        use std::sync::Mutex;

        let addr = "127.0.0.1:1".to_string();
        let launched = Arc::new(Mutex::new(Vec::<(PathBuf, u32)>::new()));
        let record = launched.clone();
        let supervisor = TosuSupervisor::default();
        let custom = supervisor.clone();
        tokio::spawn(supervise(
            supervisor.clone(),
            addr,
            move || Some(custom.custom().unwrap_or_else(|| PathBuf::from("sleep"))),
            move |bin| {
                // Every stand-in is `sleep`; the path asked for is recorded
                let child = tokio::process::Command::new("sleep")
                    .arg("30")
                    .kill_on_drop(true)
                    .spawn()?;
                record
                    .lock()
                    .unwrap()
                    .push((bin.to_path_buf(), child.id().unwrap()));
                Ok(child)
            },
        ));
        let alive = |pid: u32| std::path::Path::new(&format!("/proc/{pid}")).exists();
        let launches_reach = |n: usize| {
            let launched = launched.clone();
            async move {
                tokio::time::timeout(Duration::from_secs(2), async {
                    while launched.lock().unwrap().len() < n {
                        tokio::time::sleep(Duration::from_millis(10)).await;
                    }
                })
                .await
                .is_ok()
            }
        };

        assert!(launches_reach(1).await, "first launch");
        let (first_bin, first) = launched.lock().unwrap()[0].clone();
        assert_eq!(first_bin, PathBuf::from("sleep"));

        // Well inside INITIAL_BACKOFF: a change of tosu is not a crash
        supervisor.set_custom(Some(PathBuf::from("/opt/my-tosu/tosu")));
        assert!(launches_reach(2).await, "the picked tosu was not started");
        let (second_bin, second) = launched.lock().unwrap()[1].clone();
        assert_eq!(second_bin, PathBuf::from("/opt/my-tosu/tosu"));
        assert!(!alive(first), "the old tosu still runs");

        // The same choice again changes nothing
        supervisor.set_custom(Some(PathBuf::from("/opt/my-tosu/tosu")));
        tokio::time::sleep(Duration::from_millis(200)).await;
        assert_eq!(launched.lock().unwrap().len(), 2);

        supervisor.set_custom(None);
        assert!(launches_reach(3).await, "back to the usual tosu");
        assert_eq!(launched.lock().unwrap()[2].0, PathBuf::from("sleep"));
        assert!(!alive(second));
    }

    /// A restart replaces the running tosu at once, not after a crash's backoff
    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn a_restart_replaces_the_running_tosu() {
        use std::sync::Mutex;

        let launched = Arc::new(Mutex::new(Vec::<u32>::new()));
        let record = launched.clone();
        let supervisor = TosuSupervisor::default();
        // Asked for before anything runs: nothing to restart, so no second launch
        supervisor.restart();
        tokio::spawn(supervise(
            supervisor.clone(),
            "127.0.0.1:1".to_string(),
            || Some(PathBuf::from("sleep")),
            move |_| {
                let child = tokio::process::Command::new("sleep")
                    .arg("30")
                    .kill_on_drop(true)
                    .spawn()?;
                record.lock().unwrap().push(child.id().unwrap());
                Ok(child)
            },
        ));
        let alive = |pid: u32| std::path::Path::new(&format!("/proc/{pid}")).exists();
        let launches_reach = |n: usize| {
            let launched = launched.clone();
            async move {
                tokio::time::timeout(Duration::from_secs(2), async {
                    while launched.lock().unwrap().len() < n {
                        tokio::time::sleep(Duration::from_millis(10)).await;
                    }
                })
                .await
                .is_ok()
            }
        };

        assert!(launches_reach(1).await, "first launch");
        tokio::time::sleep(Duration::from_millis(200)).await;
        assert_eq!(launched.lock().unwrap().len(), 1, "the early restart ran");
        let first = launched.lock().unwrap()[0];

        supervisor.restart();
        assert!(launches_reach(2).await, "tosu was not started again");
        assert!(!alive(first), "the old tosu still runs");
    }

    #[test]
    fn a_picked_tosu_comes_first_and_a_missing_one_is_skipped() {
        let dir = tempfile::tempdir().unwrap();
        let mine = dir.path().join("tosu");
        std::fs::write(&mine, b"").unwrap();
        assert_eq!(
            find_tosu(Some(&mine)),
            Some((mine.clone(), TosuOrigin::Custom))
        );
        // Moved or deleted: the search goes on as if none was picked
        let gone = dir.path().join("gone");
        assert_eq!(find_tosu(Some(&gone)), find_tosu(None));
        assert_ne!(
            find_tosu(Some(&gone)).map(|(_, o)| o),
            Some(TosuOrigin::Custom)
        );
    }

    #[test]
    fn the_picked_tosu_is_remembered_in_a_file() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("sub").join("tosu_path");
        assert_eq!(load_custom_tosu_path(&file), None);
        save_custom_tosu_path(&file, Some(Path::new("/opt/my tosu/tosu"))).unwrap();
        assert_eq!(
            load_custom_tosu_path(&file),
            Some(PathBuf::from("/opt/my tosu/tosu"))
        );
        save_custom_tosu_path(&file, None).unwrap();
        assert_eq!(load_custom_tosu_path(&file), None);
        // Nothing to remove is not an error
        save_custom_tosu_path(&file, None).unwrap();
    }

    /// DM#1 + DM#4: pause() returns only once the child is gone, and resume()
    /// relaunches at once instead of after a crash backoff
    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn pause_waits_for_the_child_and_resume_relaunches_promptly() {
        use std::sync::Mutex;

        // A port nothing listens on, so the supervisor launches. Not a freed
        // ephemeral one: other tests' listeners (or a TCP self-connect) can
        // land on that and look like a running tosu.
        let addr = "127.0.0.1:1".to_string();
        let pids = Arc::new(Mutex::new(Vec::<u32>::new()));
        let launched = pids.clone();
        let supervisor = TosuSupervisor::default();
        tokio::spawn(supervise(
            supervisor.clone(),
            addr,
            || Some(PathBuf::from("sleep")),
            move |bin| {
                let child = tokio::process::Command::new(bin)
                    .arg("30")
                    .kill_on_drop(true)
                    .spawn()?;
                launched.lock().unwrap().push(child.id().unwrap());
                Ok(child)
            },
        ));
        let alive = |pid: u32| std::path::Path::new(&format!("/proc/{pid}")).exists();
        let launches_reach = |n: usize| {
            let pids = pids.clone();
            async move {
                tokio::time::timeout(Duration::from_secs(2), async {
                    while pids.lock().unwrap().len() < n {
                        tokio::time::sleep(Duration::from_millis(10)).await;
                    }
                })
                .await
                .is_ok()
            }
        };

        assert!(launches_reach(1).await, "first launch");
        let first = pids.lock().unwrap()[0];
        assert!(alive(first));

        supervisor.pause().await;
        assert!(
            !alive(first),
            "pause() returned with the child still running"
        );

        // Nothing is relaunched while paused
        tokio::time::sleep(Duration::from_millis(300)).await;
        assert_eq!(pids.lock().unwrap().len(), 1);

        // Well inside INITIAL_BACKOFF: a pause stop is not treated as a crash
        supervisor.resume();
        assert!(
            launches_reach(2).await,
            "resume() did not relaunch promptly"
        );

        // Pausing again works the same, and an idle supervisor pauses at once
        supervisor.pause().await;
        let second = pids.lock().unwrap()[1];
        assert!(!alive(second));
        tokio::time::timeout(Duration::from_millis(100), supervisor.pause())
            .await
            .expect("pausing with nothing running must not wait");
    }
}
