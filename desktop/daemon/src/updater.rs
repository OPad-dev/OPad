//! The update worker (docs/specs/release-and-updates.md §6, §8, §9).
//!
//! One task, woken on a slow tick, that does nothing at all unless the daemon
//! is IDLE. That is deliberate and is the §U-0.1 rule in its strongest form:
//! not merely "do not apply an update mid-map" but "do not even record that a
//! check happened", because recording it is a storage write and P1-3 forbids
//! those during PLAYING and COOLDOWN.
//!
//! It follows one channel's feed (stable or beta), sees it through this
//! install's gradual-rollout bucket, and updates tosu and the app on its own
//! when their automatic updates are on (the default), or when a person
//! presses Install. An app update never restarts the running OPad: on Linux
//! the new files are installed (deb, rpm and Arch through the update helper)
//! and start next time; on Windows, where running programs cannot be
//! replaced, the verified installer waits and runs the next time OPad starts
//! (Install now runs it at once). How the last install went is kept in
//! storage, so an install the daemon did not live to finish (the Windows
//! installer stops it) is reported correctly after the restart.

use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};
use tracing::{debug, info, warn};

use opad_ipc::{ComponentUpdate, UpdateComponent};
use opad_storage::Storage;
use opad_tosu::TosuSupervisor;
use opad_update::app::{self, AppAction};
use opad_update::client::UpdateClient;
use opad_update::manifest::current_target;
use opad_update::tosu::{self, TosuAction};
use opad_update::{
    may_update_now, rollout, ApplyPolicy, CheckSchedule, InstallOrigin, ReleaseManifest,
    UpdateError, BETA, STABLE,
};

use crate::runtime::DaemonState;

/// How often the worker wakes to ask whether a check is due. The check itself
/// is daily (§U-0.6); this only decides how soon after becoming IDLE — or
/// after a laptop wakes up — the daily check actually runs.
const TICK: Duration = Duration::from_secs(15 * 60);

/// *Check now* runs at most this often, whatever the GUI sends
const MANUAL_CHECK_MIN: Duration = Duration::from_secs(60);

pub const SCHEDULE_KEY: &str = "update.schedule";
pub const TOSU_ENABLED_KEY: &str = "update.tosu.enabled";
pub const APP_ENABLED_KEY: &str = "update.app.enabled";
/// Automatic firmware updates, once the pad has gone unused for a while
pub const FIRMWARE_AUTO_KEY: &str = "update.firmware.auto";
/// `stable` (default) or `beta`
pub const CHANNEL_KEY: &str = "update.channel";
/// How the last install went ([`UpdateResult`])
pub const LAST_RESULT_KEY: &str = "update.last_result";
/// Written just before an install is applied, removed once it has returned.
/// Still there at startup means the daemon did not see the install finish.
pub const IN_PROGRESS_KEY: &str = "update.in_progress";
/// Windows: a verified installer waiting for the next start ([`Staged`])
pub const STAGED_KEY: &str = "update.staged";
/// The automatic app install that last failed ([`AutoFailure`])
pub const APP_AUTO_FAILED_KEY: &str = "update.app.auto_failed";

/// How long a version whose automatic install failed is left alone. Each try
/// downloads the whole package, so retrying on every tick cost tens of
/// megabytes a quarter of an hour for as long as it kept failing.
const AUTO_RETRY_AFTER: Duration = Duration::from_secs(24 * 3600);

/// An automatic app install that failed: which version, and when (Unix
/// seconds). Kept in storage so a restart does not forget it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AutoFailure {
    pub version: String,
    pub at: u64,
}

/// Whether the automatic install of `available` may be tried now. Another
/// version is a new attempt; the one that failed waits [`AUTO_RETRY_AFTER`].
pub fn auto_install_due(failed: Option<&AutoFailure>, available: &str, now: u64) -> bool {
    match failed {
        Some(f) if f.version == available => now.saturating_sub(f.at) >= AUTO_RETRY_AFTER.as_secs(),
        _ => true,
    }
}

/// Whether the system says the network costs per byte (a phone hotspot, a
/// metered connection). An automatic app update, tens of megabytes, waits
/// for another network; Install pressed by hand still downloads (D3-15).
/// Linux asks NetworkManager; elsewhere, and without it, the answer is no.
async fn on_metered_network() -> bool {
    #[cfg(target_os = "linux")]
    {
        let metered = async {
            let conn = zbus::Connection::system().await.ok()?;
            let reply = conn
                .call_method(
                    Some("org.freedesktop.NetworkManager"),
                    "/org/freedesktop/NetworkManager",
                    Some("org.freedesktop.DBus.Properties"),
                    "Get",
                    &("org.freedesktop.NetworkManager", "Metered"),
                )
                .await
                .ok()?;
            let value: zbus::zvariant::OwnedValue = reply.body().deserialize().ok()?;
            u32::try_from(value).ok()
        };
        let state = tokio::time::timeout(Duration::from_secs(2), metered)
            .await
            .ok()
            .flatten();
        if is_metered(state) {
            debug!("Automatic update waits: the network is metered");
            return true;
        }
    }
    false
}

/// NetworkManager's NMMetered: 1 yes and 3 guessed yes are metered; 0
/// unknown, 2 no and 4 guessed no are not
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn is_metered(state: Option<u32>) -> bool {
    matches!(state, Some(1 | 3))
}

pub fn unix_now() -> u64 {
    SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// Where the last verified feed of a channel is kept between runs, with its
/// signature. Not under `updates/`, which is cleared after an install.
fn saved_feed_paths(channel: &str) -> Option<(std::path::PathBuf, std::path::PathBuf)> {
    let dir = opad_model::paths::state_dir().ok()?.join("feed");
    Some((
        dir.join(format!("{channel}.json")),
        dir.join(format!("{channel}.json.minisig")),
    ))
}

/// Keeps a freshly verified feed for the next start. The daemon used to hold
/// it in memory only, so after every restart there was no firmware offer and
/// nothing to install until the next daily check came due.
fn save_feed(feed: &ReleaseManifest) {
    let (Some(signed), Some((json, signature))) =
        (feed.signed.as_ref(), saved_feed_paths(&feed.channel))
    else {
        return;
    };
    let written = json
        .parent()
        .map_or(Ok(()), std::fs::create_dir_all)
        .and_then(|()| std::fs::write(&json, &signed.bytes))
        .and_then(|()| std::fs::write(&signature, &signed.signature));
    if let Err(e) = written {
        debug!("Could not keep the update feed for the next start: {}", e);
    }
}

/// The feed kept by [`save_feed`], verified again from its bytes exactly as
/// one from the network is. `None` when there is none, or it no longer passes
/// (wrong signature, expired, older than one already seen).
fn load_saved_feed(
    storage: &Arc<Mutex<Option<Storage>>>,
    channel: &str,
) -> Option<ReleaseManifest> {
    let (json, signature) = saved_feed_paths(channel)?;
    let bytes = std::fs::read(&json).ok()?;
    let signature = std::fs::read_to_string(&signature).ok()?;
    let schedule: CheckSchedule = read_json(storage, SCHEDULE_KEY).unwrap_or_default();
    let seen = schedule.serials.get(channel).copied();
    match opad_update::client::reload_manifest(bytes, signature, channel, SystemTime::now(), seen) {
        Ok(feed) => Some(feed),
        Err(e) => {
            info!("The update feed kept from the last run is not used: {}", e);
            None
        }
    }
}

/// What the GUI shows for each updater (§U-0.4)
#[derive(Debug, Clone, Default)]
pub struct UpdateStatus {
    pub tosu: ComponentUpdate,
    pub app: ComponentUpdate,
    pub last_check: Option<SystemTime>,
    pub last_error: Option<String>,
    /// The app was replaced on disk (or, on Windows, its installer waits for
    /// the next start), so the running daemon and GUI are the old binaries;
    /// the new version runs from the next start (§U-2)
    pub restart_required: bool,
    /// The version installed but not running yet (with `restart_required`)
    pub pending_version: Option<String>,
    pub channel: String,
    /// A check is running right now
    pub checking: bool,
    /// How the last install went, as a sentence
    pub last_result: Option<String>,
    /// Counts finished checks, so a client can wait for the one it asked for
    /// (D6-04)
    pub check_seq: u64,
}

pub type SharedUpdateStatus = Arc<Mutex<UpdateStatus>>;

#[derive(Debug, Clone, Copy)]
pub enum UpdateCommand {
    /// A person pressed Install: also with automatic updates off, and on
    /// Windows the installer runs at once
    Install(UpdateComponent),
    /// *Check now*
    Check,
    /// The channel setting changed: drop the old channel's feed and check
    ChannelChanged,
}

/// The last feed that passed verification, as this install sees it (its
/// rollout bucket applied).
///
/// Shared rather than kept inside the worker because the firmware flash is
/// driven from an IPC handler, and it must use a feed this daemon actually
/// verified — never re-fetch one at the moment of flashing, where a failure
/// would land between the consent and the write.
pub type SharedManifest = Arc<Mutex<Option<ReleaseManifest>>>;

/// The handle IPC handlers use to read status and ask for an install
#[derive(Clone)]
pub struct UpdateService {
    status: SharedUpdateStatus,
    manifest: SharedManifest,
    commands: tokio::sync::mpsc::UnboundedSender<UpdateCommand>,
    /// The tosu the daemon runs: the one the updater stops for an update,
    /// and the one `SetTosuPath` picks
    tosu: TosuSupervisor,
    /// When the last *Check now* was accepted
    last_manual: Arc<Mutex<Option<Instant>>>,
}

impl UpdateService {
    pub fn tosu(&self) -> &TosuSupervisor {
        &self.tosu
    }

    pub fn status(&self) -> UpdateStatus {
        self.status.lock().clone()
    }

    /// The verified feed, or `None` if no check has succeeded yet.
    pub fn manifest(&self) -> Option<ReleaseManifest> {
        self.manifest.lock().clone()
    }

    pub fn request_install(&self, component: UpdateComponent) -> Result<(), String> {
        self.send(UpdateCommand::Install(component))
    }

    /// Starts a *Check now*: `Ok(false)` when one was accepted under a
    /// minute ago, which is answered from here rather than dropped by the
    /// worker after the caller was told it started (D6-04)
    pub fn request_check(&self) -> Result<bool, String> {
        {
            let mut last = self.last_manual.lock();
            if last.is_some_and(|t| t.elapsed() < MANUAL_CHECK_MIN) {
                return Ok(false);
            }
            *last = Some(Instant::now());
        }
        self.send(UpdateCommand::Check).map(|()| true)
    }

    /// Call after writing a new [`CHANNEL_KEY`]
    pub fn channel_changed(&self) -> Result<(), String> {
        self.send(UpdateCommand::ChannelChanged)
    }

    fn send(&self, command: UpdateCommand) -> Result<(), String> {
        self.commands
            .send(command)
            .map_err(|_| "The update worker is not running".to_string())
    }
}

/// One install's outcome, kept in storage under [`LAST_RESULT_KEY`]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UpdateResult {
    pub component: String,
    pub from: String,
    pub to: String,
    pub ok: bool,
    pub message: String,
    /// RFC 3339
    pub at: String,
}

impl UpdateResult {
    fn new(component: &str, from: &str, to: &str, ok: bool, message: impl Into<String>) -> Self {
        Self {
            component: component.to_string(),
            from: from.to_string(),
            to: to.to_string(),
            ok,
            message: message.into(),
            at: chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true),
        }
    }

    pub fn sentence(&self) -> String {
        let name = match self.component.as_str() {
            "app" => "OPad",
            "firmware" => "The pad's firmware",
            "tosu" => "tosu",
            other => other,
        };
        // In the user's time zone: "22 Nov, 17:27"
        let at = chrono::DateTime::parse_from_rfc3339(&self.at)
            .map(|t| {
                t.with_timezone(&chrono::Local)
                    .format("%-d %b, %H:%M")
                    .to_string()
            })
            .unwrap_or_else(|_| self.at.clone());
        if self.ok {
            format!("{name} updated from {} to {} ({at})", self.from, self.to)
        } else {
            format!(
                "{name} update from {} to {} failed ({at}): {}",
                self.from, self.to, self.message
            )
        }
    }
}

/// A Windows installer downloaded and verified, kept under [`STAGED_KEY`]
/// until the next start runs it
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Staged {
    pub version: String,
    pub path: String,
    /// The installer's signed SHA-256, checked again right before it runs
    /// (D3-05). Empty for one staged by an older daemon: it is not run.
    #[serde(default)]
    pub sha256: String,
}

/// Whether a staged installer may run now: newer than `running`, still there,
/// and still the file that was verified (D3-05)
pub fn staged_installer_ready(staged: &Staged, running: &str) -> bool {
    let path = std::path::Path::new(&staged.path);
    opad_update::version::is_newer(&staged.version, running)
        && path.is_file()
        && !staged.sha256.is_empty()
        && opad_update::verify::check_hash("installer", path, &staged.sha256).is_ok()
}

/// Where the firmware auto-update's last failure is kept, so a restart does
/// not retry a flash that just failed (D3-06)
pub const FIRMWARE_AUTO_FAILED_KEY: &str = "update.firmware.auto_failed";

/// The automatic firmware update that failed last, if any
pub fn firmware_auto_failure(storage: &Arc<Mutex<Option<Storage>>>) -> Option<AutoFailure> {
    read_json(storage, FIRMWARE_AUTO_FAILED_KEY)
}

/// Remembers that the automatic firmware update to `version` failed now
pub fn remember_firmware_auto_failure(storage: &Arc<Mutex<Option<Storage>>>, version: &str) {
    let failure = AutoFailure {
        version: version.to_string(),
        at: unix_now(),
    };
    write_json(storage, FIRMWARE_AUTO_FAILED_KEY, &failure);
}

/// The install the daemon was applying, kept under [`IN_PROGRESS_KEY`]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InProgress {
    pub component: String,
    pub from: String,
    pub to: String,
}

/// What an install still marked in progress at startup means. The Windows
/// installer stops the daemon on purpose, so a missing "finished" is not
/// itself a failure: what decides it is the version now running.
pub fn resolve_interrupted(in_progress: &InProgress, running_version: &str) -> UpdateResult {
    if in_progress.component == "app" && running_version == in_progress.to {
        UpdateResult::new("app", &in_progress.from, &in_progress.to, true, "")
    } else {
        UpdateResult::new(
            &in_progress.component,
            &in_progress.from,
            &in_progress.to,
            false,
            "it was interrupted before it finished; the previous version is still installed",
        )
    }
}

pub fn spawn_update_worker(
    daemon_state: Arc<Mutex<DaemonState>>,
    storage: Arc<Mutex<Option<Storage>>>,
    tosu_supervisor: TosuSupervisor,
) -> UpdateService {
    // What is installed is known before any check: the GUI shows it at once
    let bundled_tosu = tosu::bundled_dir().ok();
    let status: SharedUpdateStatus = Arc::new(Mutex::new(UpdateStatus {
        channel: read_channel(&storage),
        app: ComponentUpdate {
            installed: Some(env!("CARGO_PKG_VERSION").to_string()),
            enabled: read_flag(&storage, APP_ENABLED_KEY),
            ..Default::default()
        },
        tosu: ComponentUpdate {
            installed: bundled_tosu.as_deref().and_then(tosu::installed_version),
            enabled: read_flag(&storage, TOSU_ENABLED_KEY),
            with_app: !InstallOrigin::detect().owns_bundled_tosu(),
            ..Default::default()
        },
        ..Default::default()
    }));
    let shared_manifest: SharedManifest = Arc::new(Mutex::new(None));
    let (commands, mut command_rx) = tokio::sync::mpsc::unbounded_channel();
    let service = UpdateService {
        status: status.clone(),
        manifest: shared_manifest.clone(),
        commands,
        tosu: tosu_supervisor.clone(),
        last_manual: Arc::new(Mutex::new(None)),
    };

    recover_interrupted(&storage, &status);
    run_staged_installer(&storage, &status);

    tokio::spawn(async move {
        // Spread the first check out a little: a machine that just booted is
        // busy, and every install checking at login is the pattern §U-0.6
        // warns about.
        // The feed verified in the last run, so the firmware offer and
        // Install work from the start instead of after the next daily check
        let mut manifest: Option<ReleaseManifest> =
            load_saved_feed(&storage, &read_channel(&storage)).map(|feed| {
                let install_id = daemon_state.lock().install_id.clone();
                rollout::for_install(&feed, install_id.as_deref())
            });
        if let Some(m) = &manifest {
            shared_manifest.lock().replace(m.clone());
            if let Err(e) = check_app(m, &daemon_state, &storage, &status) {
                debug!("App update check on the kept feed failed: {}", e);
            }
        }
        let mut auto_failed: Option<AutoFailure> = read_json(&storage, APP_AUTO_FAILED_KEY);

        tokio::time::sleep(Duration::from_secs(90)).await;

        // An interval, not a sleep inside the loop: `tick()` fires immediately
        // the first time, so the first check happens at the 90 s mark above.
        let mut ticker = tokio::time::interval(TICK);

        loop {
            let force = tokio::select! {
                _ = ticker.tick() => false,
                Some(command) = command_rx.recv() => match command {
                    // Rate-limited where it is asked for (request_check)
                    UpdateCommand::Check => true,
                    UpdateCommand::ChannelChanged => {
                        let channel = read_channel(&storage);
                        info!("Update channel is now {}", channel);
                        status.lock().channel = channel;
                        // The old channel's feed says nothing about this one
                        manifest = None;
                        shared_manifest.lock().take();
                        true
                    }
                    UpdateCommand::Install(component) => {
                        let result = match component {
                            UpdateComponent::App => {
                                install_app(manifest.as_ref(), &daemon_state, &storage, &status, false).await
                            }
                            UpdateComponent::Tosu => match &manifest {
                                Some(m) => {
                                    update_tosu(m, &daemon_state, &storage, &tosu_supervisor, &status, true).await
                                }
                                None => Err(UpdateError::Http(
                                    "No verified update feed yet; check for updates first".to_string(),
                                )),
                            },
                            // §U-3: an app update must never trigger a firmware
                            // update. A flash is unreachable from here by design;
                            // it goes through InstallFirmwareUpdate, which takes
                            // consent and syncs the counters first.
                            UpdateComponent::Firmware => Err(UpdateError::Http(
                                "Firmware updates are not applied by the updater (§U-3)".to_string(),
                            )),
                        };
                        if let Err(e) = result {
                            warn!("Applying the update failed: {}", e);
                            status.lock().last_error = Some(e.to_string());
                        }
                        continue;
                    }
                },
            };

            status.lock().checking = true;
            let have_cached = manifest.is_some();
            let checked = check(
                &daemon_state,
                &storage,
                &tosu_supervisor,
                &status,
                have_cached,
                force,
            )
            .await;
            {
                let mut s = status.lock();
                s.checking = false;
                s.check_seq += 1;
            }
            match checked {
                Ok(Some(m)) => {
                    shared_manifest.lock().replace(m.clone());
                    manifest = Some(m);
                }
                Ok(None) => {}
                Err(e) => {
                    warn!("Update check failed: {}", e);
                    status.lock().last_error = Some(e.to_string());
                }
            }
            // A feed held since an earlier check may have expired meanwhile:
            // a server answering 304 for ever must not keep it usable
            if let Some(expired) = manifest.as_ref().and_then(|m| {
                opad_update::manifest::check_feed(m, &m.channel, SystemTime::now().into(), None)
                    .err()
            }) {
                warn!("Dropping the update feed held in memory: {}", expired);
                manifest = None;
                shared_manifest.lock().take();
            }

            // Automatic updates: install what the check found, while no map
            // is being played. A version that failed waits a day before it
            // is downloaded and tried again; a map in the way is not a
            // failure and is simply tried on the next tick.
            let (ready, available) = {
                let s = status.lock();
                (s.app.ready_to_install, s.app.available.clone())
            };
            if let (true, Some(available)) = (ready, available) {
                if read_flag(&storage, APP_ENABLED_KEY)
                    && auto_install_due(auto_failed.as_ref(), &available, unix_now())
                    && !on_metered_network().await
                {
                    if let Err(e) =
                        install_app(manifest.as_ref(), &daemon_state, &storage, &status, true).await
                    {
                        warn!(
                            "Automatic update to {} failed; not tried again for a day: {}",
                            available, e
                        );
                        status.lock().last_error = Some(e.to_string());
                        let failure = AutoFailure {
                            version: available,
                            at: unix_now(),
                        };
                        write_json(&storage, APP_AUTO_FAILED_KEY, &failure);
                        auto_failed = Some(failure);
                    }
                }
            }
        }
    });

    service
}

/// Turns an install still marked in progress into a result, and clears the
/// staging directory of anything it left behind.
fn recover_interrupted(storage: &Arc<Mutex<Option<Storage>>>, status: &SharedUpdateStatus) {
    let stored: Option<UpdateResult> = read_json(storage, LAST_RESULT_KEY);
    if let Some(in_progress) = read_json::<InProgress>(storage, IN_PROGRESS_KEY) {
        let result = resolve_interrupted(&in_progress, env!("CARGO_PKG_VERSION"));
        info!("{}", result.sentence());
        write_json(storage, LAST_RESULT_KEY, &result);
        remove_key(storage, IN_PROGRESS_KEY);
        status.lock().last_result = Some(result.sentence());
        if let Ok(dir) = opad_model::paths::state_dir() {
            let _ = std::fs::remove_dir_all(dir.join("updates"));
        }
    } else if let Some(result) = stored {
        status.lock().last_result = Some(result.sentence());
    }
}

/// Returns the feed when a fresh one was fetched, so the worker can keep it
/// for a later Install command without re-fetching and re-verifying.
/// `have_cached` is whether the worker already holds one; without it the
/// check is unconditional (the stored ETag survives a restart, the feed does
/// not). `force` is *Check now*: it skips the daily schedule, never the
/// IDLE rule.
async fn check(
    daemon_state: &Arc<Mutex<DaemonState>>,
    storage: &Arc<Mutex<Option<Storage>>>,
    tosu_supervisor: &TosuSupervisor,
    status: &SharedUpdateStatus,
    have_cached: bool,
    force: bool,
) -> Result<Option<ReleaseManifest>, UpdateError> {
    let mode = daemon_state.lock().mode;

    // Not idle: change nothing, write nothing, do not even look.
    if let Err(reason) = may_update_now(mode, true) {
        debug!("Skipping the update check: {}", reason);
        return Ok(None);
    }

    let channel = read_channel(storage);
    let mut schedule: CheckSchedule = read_json(storage, SCHEDULE_KEY).unwrap_or_default();
    schedule.switch_channel(&channel);
    let now = SystemTime::now();
    if !force && !schedule.due_at(now) {
        return Ok(None);
    }

    let client = UpdateClient::new(&channel)?;
    let fetched = client.fetch_manifest(&mut schedule, now, have_cached).await;
    // The schedule is recorded whatever happened, so a failure backs off
    // instead of retrying on every tick.
    write_json(storage, SCHEDULE_KEY, &schedule);
    {
        let mut s = status.lock();
        s.last_check = schedule.last_check;
        s.last_error = schedule.last_error.clone();
    }

    let Some(feed) = fetched? else {
        debug!("Update feed unchanged since the last check");
        return Ok(None);
    };
    save_feed(&feed);

    // What this install is offered: components still rolling out to others
    // are left out (§9.2)
    let install_id = daemon_state.lock().install_id.clone();
    let feed = rollout::for_install(&feed, install_id.as_deref());

    // tosu updates itself; the app only reports, and waits to be told (§U-2).
    if let Err(e) = update_tosu(&feed, daemon_state, storage, tosu_supervisor, status, false).await
    {
        warn!("tosu update failed: {}", e);
        status.lock().last_error = Some(e.to_string());
    }

    // Reported, not propagated — exactly like the tosu arm above. A feed that
    // carries no app artifact for this platform (an unsupported arch, or a
    // release that shipped one component late) must not throw the whole feed
    // away: the firmware offer is read from it too.
    if let Err(e) = check_app(&feed, daemon_state, storage, status) {
        warn!("App update check failed: {}", e);
        status.lock().last_error = Some(e.to_string());
    }
    Ok(Some(feed))
}

/// The version whose files are installed: the running one, or one installed
/// since that is waiting for the next start. Planning from it keeps a daily
/// check from installing the same update again while the old OPad runs.
fn installed_version(status: &SharedUpdateStatus) -> String {
    let s = status.lock();
    match (&s.pending_version, s.restart_required) {
        (Some(v), true) => v.clone(),
        _ => env!("CARGO_PKG_VERSION").to_string(),
    }
}

/// Records whether an app update is available and can be installed. The
/// automatic-updates switch does not enter into it: with it off, the user
/// can still press Install. Installing is the worker's job (after a check,
/// with the switch on) or the Install command's.
fn check_app(
    manifest: &ReleaseManifest,
    daemon_state: &Arc<Mutex<DaemonState>>,
    storage: &Arc<Mutex<Option<Storage>>>,
    status: &SharedUpdateStatus,
) -> Result<(), UpdateError> {
    let enabled = read_flag(storage, APP_ENABLED_KEY);
    let installed = installed_version(status);
    let origin = InstallOrigin::detect();
    let mode = daemon_state.lock().mode;

    let action = app::plan(
        manifest,
        &installed,
        origin,
        current_target(),
        may_update_now(mode, true),
    )?;
    let notes_url = manifest
        .component(opad_update::APP)
        .and_then(|c| c.notes_url.clone());

    {
        let mut s = status.lock();
        s.app.installed = Some(env!("CARGO_PKG_VERSION").to_string());
        s.app.enabled = enabled;
        s.app.notes_url = None;
        match &action {
            AppAction::UpToDate { .. } | AppAction::Defer { .. } => {
                s.app.available = None;
                s.app.ready_to_install = false;
                s.app.notify_only = false;
            }
            AppAction::NotifyOnly { available, notes } => {
                s.app.available = Some(available.clone());
                s.app.notes = notes.clone();
                s.app.notes_url = notes_url;
                s.app.notify_only = true;
                s.app.ready_to_install = false;
            }
            AppAction::Available {
                available, notes, ..
            } => {
                s.app.available = Some(available.clone());
                s.app.notes = notes.clone();
                s.app.notes_url = notes_url;
                s.app.notify_only = false;
                s.app.ready_to_install = true;
            }
        }
    }

    if let AppAction::Available { available, .. } = &action {
        info!("OPad {} is available to install", available);
    }
    Ok(())
}

/// Installs the available app update: `automatic` after a check with
/// automatic updates on, otherwise because a person pressed Install.
///
/// The running OPad is never stopped (§U-2): its files are replaced and the
/// new version runs from the next start. The one exception is a Windows
/// Install pressed by hand, which runs the installer at once (it closes OPad
/// and starts the new one); an automatic Windows update leaves the verified
/// installer for the next start instead, as Windows cannot replace a running
/// program.
async fn install_app(
    manifest: Option<&ReleaseManifest>,
    daemon_state: &Arc<Mutex<DaemonState>>,
    storage: &Arc<Mutex<Option<Storage>>>,
    status: &SharedUpdateStatus,
    automatic: bool,
) -> Result<(), UpdateError> {
    let manifest = manifest.ok_or_else(|| {
        UpdateError::Http("No verified update feed yet; check for updates first".to_string())
    })?;

    // Installing can restart or replace this daemon, which would cut off a
    // flash it is in the middle of
    if let Some(holder) = daemon_state.lock().flash {
        if automatic {
            debug!("App update waits: {}", holder.busy_reason());
            return Ok(());
        }
        return Err(UpdateError::Http(format!(
            "{}. Install the update once that has finished.",
            holder.busy_reason()
        )));
    }

    let mode = daemon_state.lock().mode;
    // Install pressed with a Windows installer already downloaded: run it now
    // rather than answer "already the newest version" (D3-06)
    if !automatic && read_json::<Staged>(storage, STAGED_KEY).is_some() {
        if let Err(reason) = may_update_now(mode, true) {
            return Err(UpdateError::Http(format!(
                "The update cannot be installed right now: {reason}"
            )));
        }
        run_staged_installer(storage, status);
        return Ok(());
    }
    let origin = InstallOrigin::detect();
    let running = env!("CARGO_PKG_VERSION");
    let installed = installed_version(status);
    let action = app::plan(
        manifest,
        &installed,
        origin,
        current_target(),
        may_update_now(mode, true),
    )?;

    let (available, artifact, policy) = match action {
        AppAction::Available {
            available,
            artifact,
            policy,
            ..
        } => (available, artifact, policy),
        // A map in the way, or nothing newer after all: for the automatic
        // install that is "not now", not a failure to report or remember
        AppAction::Defer { reason } if automatic => {
            debug!("App update waits: {}", reason);
            return Ok(());
        }
        AppAction::UpToDate { .. } if automatic => return Ok(()),
        AppAction::Defer { reason } => {
            return Err(UpdateError::Http(format!(
                "The update cannot be installed right now: {reason}"
            )))
        }
        AppAction::UpToDate { version } => {
            return Err(UpdateError::Http(format!(
                "OPad {version} is already the newest version"
            )))
        }
        AppAction::NotifyOnly { available, .. } => {
            return Err(UpdateError::Http(format!(
                "OPad {available} is available, but this install cannot update itself"
            )))
        }
    };

    let client = UpdateClient::for_artifacts()?;
    let bytes = client.fetch_artifact(&artifact).await?;

    // The download took time. A map may have started in it, or a flash: the
    // checks made before it are made again before anything is applied (§U-0.1)
    let blocked = {
        let st = daemon_state.lock();
        may_update_now(st.mode, true)
            .err()
            .map(|reason| reason.to_string())
            .or(st.flash.map(|h| h.busy_reason().to_string()))
    };
    if let Some(reason) = blocked {
        if automatic {
            debug!("App update downloaded but not applied: {}", reason);
            return Ok(());
        }
        return Err(UpdateError::Http(format!(
            "The update was downloaded but not installed ({reason}). Try again in a moment."
        )));
    }

    // The verified bytes go to a file the apply step can hand to the helper
    // or run. It lives in the state directory, not /tmp, so a hardened /tmp
    // mounted noexec cannot break the Windows installer path.
    let staging = opad_model::paths::state_dir()
        .map_err(|e| UpdateError::Io(std::io::Error::other(e.to_string())))?
        .join("updates");
    // A fixed name per kind, never one taken from the URL (D3-08)
    let file_name = match policy {
        ApplyPolicy::Installer => "opad-update.exe",
        ApplyPolicy::Helper(pm) => opad_update::helper::package_file_name(pm),
        ApplyPolicy::DirectReplace => "opad-update.AppImage",
        ApplyPolicy::NotifyOnly => "opad-update",
    };
    let target = staging.join(file_name);
    opad_update::download::stage_bytes(&target, &bytes, &artifact.sha256, &artifact.url)?
        .install_to(&target)?;

    // Windows, automatically: the installer waits for the next start
    if policy == ApplyPolicy::Installer && automatic {
        write_json(
            storage,
            STAGED_KEY,
            &Staged {
                version: available.clone(),
                path: target.display().to_string(),
                sha256: artifact.sha256.clone(),
            },
        );
        let mut s = status.lock();
        s.restart_required = true;
        s.pending_version = Some(available.clone());
        s.app.ready_to_install = false;
        info!(
            "OPad {} downloaded and verified; it is installed the next time OPad starts",
            available
        );
        return Ok(());
    }

    // The helper checks the package against the signed feed itself, so it
    // gets the exact bytes this daemon verified
    let feed_files = if let ApplyPolicy::Helper(_) = policy {
        let signed = manifest.signed.as_ref().ok_or_else(|| {
            UpdateError::Http("the verified feed's bytes were not kept".to_string())
        })?;
        let feed = staging.join("feed.json");
        let signature = staging.join("feed.json.minisig");
        std::fs::write(&feed, &signed.bytes)?;
        std::fs::write(&signature, &signed.signature)?;
        Some((feed, signature))
    } else {
        None
    };

    // Marked before applying: the Windows installer stops this daemon on
    // purpose, and the next one reads this to say how it went
    write_json(
        storage,
        IN_PROGRESS_KEY,
        &InProgress {
            component: "app".to_string(),
            from: running.to_string(),
            to: available.clone(),
        },
    );

    // Blocking, and a package manager can take minutes: off the runtime's
    // worker threads
    let applied = {
        let target = target.clone();
        let feed_files = feed_files.clone();
        tokio::task::spawn_blocking(move || apply_downloaded(policy, origin, &target, feed_files))
            .await
            .map_err(|e| UpdateError::Io(std::io::Error::other(format!("apply step: {e}"))))
            .and_then(|r| r)
    };

    // Windows: the installer was only started. It closes this daemon, and
    // the next one reports how it went (recover_interrupted, which also
    // clears the staging directory); the file must stay until it has run.
    if policy == ApplyPolicy::Installer {
        applied?;
        info!("Started the OPad {} installer; it restarts OPad", available);
        return Ok(());
    }

    // A .deb or an installer is worth tens of megabytes and has done its job.
    // Leaving it behind would put it on §W2-3's list of things to clean up for
    // no reason. Direct replacement consumes the file itself, so a missing one
    // is not an error.
    let _ = std::fs::remove_file(&target);
    if let Some((feed, signature)) = &feed_files {
        let _ = std::fs::remove_file(feed);
        let _ = std::fs::remove_file(signature);
    }

    let result = match &applied {
        Ok(()) => UpdateResult::new("app", running, &available, true, ""),
        Err(e) => UpdateResult::new("app", running, &available, false, e.to_string()),
    };
    write_json(storage, LAST_RESULT_KEY, &result);
    remove_key(storage, IN_PROGRESS_KEY);
    status.lock().last_result = Some(result.sentence());
    applied?;

    {
        let mut s = status.lock();
        s.restart_required = true;
        s.pending_version = Some(available.clone());
        s.app.ready_to_install = false;
        s.app.available = None;
    }
    info!(
        "OPad {} installed; it runs from the next time OPad starts",
        available
    );
    Ok(())
}

/// Windows: at startup, runs an installer an automatic update left for the
/// next start. It closes OPad (this daemon included) and starts the new
/// version. Run once: an install marked in progress at startup has already
/// been tried, and [`recover_interrupted`] reports how it went.
fn run_staged_installer(storage: &Arc<Mutex<Option<Storage>>>, status: &SharedUpdateStatus) {
    let Some(staged) = read_json::<Staged>(storage, STAGED_KEY) else {
        return;
    };
    remove_key(storage, STAGED_KEY);
    let running = env!("CARGO_PKG_VERSION");
    let path = std::path::PathBuf::from(&staged.path);
    if !staged_installer_ready(&staged, running) {
        if path.is_file() {
            warn!(
                "Not running the OPad {} installer kept from earlier: it is not the file that was verified",
                staged.version
            );
        }
        let _ = std::fs::remove_file(&path);
        return;
    }
    info!("Installing OPad {} (downloaded earlier)", staged.version);
    write_json(
        storage,
        IN_PROGRESS_KEY,
        &InProgress {
            component: "app".to_string(),
            from: running.to_string(),
            to: staged.version.clone(),
        },
    );
    if let Err(e) = spawn_installer(&path) {
        warn!(
            "Could not start the OPad {} installer: {}",
            staged.version, e
        );
        let failed = UpdateResult::new("app", running, &staged.version, false, e.to_string());
        write_json(storage, LAST_RESULT_KEY, &failed);
        remove_key(storage, IN_PROGRESS_KEY);
        status.lock().last_result = Some(failed.sentence());
        let _ = std::fs::remove_file(&path);
    }
}

/// Starts the Windows installer outside this daemon's process tree, and does
/// not wait for it. installer.iss stops OPad with `taskkill /T`, which ends
/// the daemon's whole tree: an installer the daemon started directly would
/// end itself with it. `cmd /c start` makes cmd its parent, and cmd exits at
/// once.
fn spawn_installer(path: &std::path::Path) -> std::io::Result<()> {
    let cmd = app::installer_command(path);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        let args = cmd[1..].join(" ");
        std::process::Command::new("cmd")
            .raw_arg(format!("/C start \"\" \"{}\" {args}", cmd[0]))
            .creation_flags(CREATE_NO_WINDOW)
            .spawn()
            .map(|_| ())
    }
    #[cfg(not(windows))]
    {
        std::process::Command::new(&cmd[0])
            .args(&cmd[1..])
            .spawn()
            .map(|_| ())
    }
}

fn apply_downloaded(
    policy: ApplyPolicy,
    origin: InstallOrigin,
    file: &std::path::Path,
    feed_files: Option<(std::path::PathBuf, std::path::PathBuf)>,
) -> Result<(), UpdateError> {
    use std::process::Command;

    // Install now on Windows: the installer closes OPad, this daemon too,
    // and starts the new version; the next daemon reports how it went
    if policy == ApplyPolicy::Installer {
        return spawn_installer(file).map_err(UpdateError::Io);
    }
    let cmd = match (policy, &feed_files) {
        (ApplyPolicy::Helper(_), Some((feed, signature))) => {
            Some(app::helper_command(file, feed, signature))
        }
        _ => None,
    };
    if let Some(cmd) = cmd {
        let output = Command::new(&cmd[0])
            .args(&cmd[1..])
            .output()
            .map_err(|e| UpdateError::Io(std::io::Error::other(format!("{}: {e}", cmd[0]))))?;
        let stderr = String::from_utf8_lossy(&output.stderr);
        for line in stderr.lines().filter(|l| !l.trim().is_empty()) {
            info!("{}", line);
        }
        if !output.status.success() {
            // pkexec: 126 = not authorised, 127 = no such helper (a package
            // from before the helper existed, or a missing polkit)
            let why = match output.status.code() {
                Some(126) => "polkit did not allow the update helper".to_string(),
                Some(127) => format!("{} or pkexec is missing", app::HELPER_PATH),
                _ => stderr
                    .lines()
                    .rev()
                    .find(|l| !l.trim().is_empty())
                    .unwrap_or("")
                    .trim()
                    .to_string(),
            };
            return Err(UpdateError::Http(format!(
                "{} exited with {:?}: {why}; the running version is unchanged",
                cmd[0],
                output.status.code()
            )));
        }
        return Ok(());
    }

    // Direct replacement: the user owns every one of these files.
    match origin {
        InstallOrigin::AppImage => {
            let current = std::env::var_os("APPIMAGE")
                .map(std::path::PathBuf::from)
                .ok_or_else(|| {
                    UpdateError::Io(std::io::Error::other(
                        "$APPIMAGE is not set, so there is no AppImage to replace",
                    ))
                })?;
            replace_file(file, &current)?;
            Ok(())
        }
        // Nothing else replaces itself: `make install-user` and source
        // installs are told about updates, never updated (D3-04, D3-09)
        other => Err(UpdateError::Http(format!(
            "a {other:?} install does not update itself; the running version is unchanged"
        ))),
    }
}

/// Moves `staged` over `target`. The staged file sits in the state directory,
/// and `$APPIMAGE` can be on another filesystem (`/opt`, a second drive),
/// where rename fails with EXDEV. Then the bytes are copied to a temporary
/// file beside the target, made executable, synced and renamed there, so
/// the target is still replaced in one step. `staged` is only read here; the
/// caller removes it once this has returned.
fn replace_file(staged: &std::path::Path, target: &std::path::Path) -> std::io::Result<()> {
    match std::fs::rename(staged, target) {
        Err(e) if e.kind() == std::io::ErrorKind::CrossesDevices => {
            debug!(
                "{} is on another filesystem; copying the update into place",
                target.display()
            );
            copy_replace(staged, target)
        }
        other => other,
    }
}

fn copy_replace(staged: &std::path::Path, target: &std::path::Path) -> std::io::Result<()> {
    let dir = target.parent().ok_or_else(|| {
        std::io::Error::other(format!("{} has no parent directory", target.display()))
    })?;
    let name = target
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "opad-update".to_string());
    let tmp = dir.join(format!(".{name}.incoming"));
    let result = (|| {
        std::fs::copy(staged, &tmp)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o755))?;
        }
        // Opened for writing: Windows refuses FlushFileBuffers on a read-only handle
        std::fs::OpenOptions::new()
            .write(true)
            .open(&tmp)?
            .sync_all()?;
        std::fs::rename(&tmp, target)
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    result
}

/// Updates the bundled tosu when the feed has a newer build. `force` is the
/// GUI's *Update now*: it runs even with automatic tosu updates switched off,
/// but never during a map.
async fn update_tosu(
    manifest: &ReleaseManifest,
    daemon_state: &Arc<Mutex<DaemonState>>,
    storage: &Arc<Mutex<Option<Storage>>>,
    supervisor: &TosuSupervisor,
    status: &SharedUpdateStatus,
    force: bool,
) -> Result<(), UpdateError> {
    let enabled = read_flag(storage, TOSU_ENABLED_KEY);
    let bundled_dir = tosu::bundled_dir()?;
    let installed = tosu::installed_version(&bundled_dir);
    let installed_revision = tosu::installed_revision(&bundled_dir);
    let origin = InstallOrigin::detect();

    // Re-read the mode: fetching the feed took time, and the user may have
    // started a map while it was in flight.
    let mode = daemon_state.lock().mode;

    let action = tosu::plan(
        manifest,
        installed.as_deref(),
        installed_revision,
        origin,
        current_target(),
        may_update_now(mode, enabled || force),
    )?;

    {
        let mut s = status.lock();
        s.tosu.installed = installed.clone();
        s.tosu.available = match &action {
            TosuAction::UpToDate { .. } => None,
            _ => manifest
                .component(opad_update::TOSU)
                .map(|c| c.version.clone()),
        };
        s.tosu.notes_url = manifest
            .component(opad_update::TOSU)
            .and_then(|c| c.notes_url.clone());
        s.tosu.enabled = enabled;
        s.tosu.with_app = !origin.owns_bundled_tosu();
        s.tosu.notify_only = matches!(action, TosuAction::NotifyOnly { .. });
        s.tosu.ready_to_install = matches!(
            action,
            TosuAction::Install { .. } | TosuAction::Defer { .. }
        ) && !s.tosu.notify_only;
    }

    match action {
        TosuAction::UpToDate { version } => {
            debug!("Bundled tosu {} is current", version);
        }
        TosuAction::NotifyOnly {
            installed,
            available,
        } => {
            info!(
                "tosu {} is available (this install has {}), but its files belong to the package manager; not touching them",
                available,
                if installed.is_empty() { "an unrecorded version" } else { &installed }
            );
        }
        TosuAction::Defer { reason } => {
            debug!("Deferring the tosu update: {}", reason);
        }
        TosuAction::Install {
            from,
            to,
            revision,
            artifact,
        } => {
            info!(
                "Updating the bundled tosu from {} to {} (r{})",
                from, to, revision
            );
            let client = UpdateClient::for_artifacts()?;
            let bytes = client.fetch_artifact(&artifact).await?;

            // The download took time and a map may have started in it;
            // stopping tosu now would blank the pad's screen mid-map (§U-0.1)
            if let Err(reason) = may_update_now(daemon_state.lock().mode, true) {
                if force {
                    return Err(UpdateError::Http(format!(
                        "tosu was downloaded but not updated ({reason}). Try again in a moment."
                    )));
                }
                debug!("tosu update downloaded but not applied: {}", reason);
                return Ok(());
            }

            // Hold tosu down for the swap. Windows will not replace a running
            // binary at all, and on any platform a tosu still running from the
            // old inode would hide the update until the next restart.
            supervisor.pause().await;
            let upstream_tag = manifest
                .component(opad_update::TOSU)
                .and_then(|c| c.upstream_tag.clone());
            let result = tosu::install(
                &bundled_dir,
                &bytes,
                &artifact,
                &to,
                revision,
                upstream_tag.as_deref(),
            );
            supervisor.resume();

            let shown_from = if from.is_empty() {
                "an unrecorded version"
            } else {
                from.as_str()
            };
            match result {
                Ok(()) => {
                    info!("Bundled tosu updated to {}", to);
                    let done = UpdateResult::new("tosu", shown_from, &to, true, "");
                    write_json(storage, LAST_RESULT_KEY, &done);
                    let mut s = status.lock();
                    s.last_result = Some(done.sentence());
                    s.tosu.installed = Some(to);
                    s.tosu.available = None;
                    s.tosu.ready_to_install = false;
                }
                Err(e) => {
                    // The previous binary is untouched; say so and try again
                    // on the next cycle rather than leaving a broken install.
                    warn!(
                        "tosu update to {} failed, keeping the current binary: {}",
                        to, e
                    );
                    let failed = UpdateResult::new("tosu", shown_from, &to, false, e.to_string());
                    write_json(storage, LAST_RESULT_KEY, &failed);
                    {
                        let mut s = status.lock();
                        s.last_result = Some(failed.sentence());
                        s.last_error = Some(e.to_string());
                    }
                    return Err(e);
                }
            }
        }
    }
    Ok(())
}

/// The update channel this install follows; anything unrecognised is stable
pub fn read_channel(storage: &Arc<Mutex<Option<Storage>>>) -> String {
    let guard = storage.lock();
    match guard.as_ref().map(|s| s.get_app_state(CHANNEL_KEY)) {
        Some(Ok(Some(v))) if v == BETA => BETA.to_string(),
        _ => STABLE.to_string(),
    }
}

fn remove_key(storage: &Arc<Mutex<Option<Storage>>>, key: &str) {
    let guard = storage.lock();
    if let Some(s) = guard.as_ref() {
        if let Err(e) = s.delete_app_state(key) {
            debug!("Could not remove {}: {}", key, e);
        }
    }
}

/// Records how an update the updater did not run went (the automatic
/// firmware update), where the GUI's "Last update" reads it
pub fn record_result(
    storage: &Arc<Mutex<Option<Storage>>>,
    service: &UpdateService,
    component: &str,
    from: &str,
    to: &str,
    error: Option<String>,
) {
    let result = UpdateResult::new(
        component,
        from,
        to,
        error.is_none(),
        error.unwrap_or_default(),
    );
    write_json(storage, LAST_RESULT_KEY, &result);
    service.status.lock().last_result = Some(result.sentence());
}

/// Reads a boolean setting, defaulting to enabled. A storage failure must not
/// silently switch an updater off — or on — so the default is the documented
/// one and the error is visible in the log.
pub fn read_flag(storage: &Arc<Mutex<Option<Storage>>>, key: &str) -> bool {
    let guard = storage.lock();
    match guard.as_ref().map(|s| s.get_app_state(key)) {
        Some(Ok(Some(v))) => v != "0" && !v.eq_ignore_ascii_case("false"),
        Some(Err(e)) => {
            warn!("Could not read {}: {}", key, e);
            true
        }
        _ => true,
    }
}

fn read_json<T: serde::de::DeserializeOwned>(
    storage: &Arc<Mutex<Option<Storage>>>,
    key: &str,
) -> Option<T> {
    let guard = storage.lock();
    let raw = guard.as_ref()?.get_app_state(key).ok()??;
    serde_json::from_str(&raw).ok()
}

fn write_json<T: serde::Serialize>(storage: &Arc<Mutex<Option<Storage>>>, key: &str, value: &T) {
    let Ok(json) = serde_json::to_string(value) else {
        return;
    };
    {
        let guard = storage.lock();
        if let Some(s) = guard.as_ref() {
            // A blocked write here means the mode changed under us; the next
            // idle tick records it instead.
            if let Err(e) = s.set_app_state(key, &json) {
                debug!("Could not persist {}: {}", key, e);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// D3-05: a staged installer runs only while it is still the file that
    /// was verified
    #[test]
    fn a_staged_installer_that_changed_is_not_run() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("opad-update.exe");
        std::fs::write(&path, b"signed installer").unwrap();
        let staged = Staged {
            version: "99.0.0".to_string(),
            path: path.display().to_string(),
            sha256: opad_update::verify::sha256_bytes(b"signed installer"),
        };
        assert!(staged_installer_ready(&staged, "1.0.0"));
        std::fs::write(&path, b"something else").unwrap();
        assert!(!staged_installer_ready(&staged, "1.0.0"));
        // Staged by a daemon that kept no hash
        let old = Staged {
            sha256: String::new(),
            ..staged
        };
        assert!(!staged_installer_ready(&old, "1.0.0"));
    }

    /// D3-15: only NetworkManager's "yes" and "guessed yes" are metered
    #[test]
    fn only_a_metered_network_holds_an_automatic_update() {
        assert!(is_metered(Some(1)) && is_metered(Some(3)));
        for not in [None, Some(0), Some(2), Some(4)] {
            assert!(!is_metered(not), "{not:?}");
        }
    }

    /// D3-06: the firmware auto-update's failure survives a restart
    #[test]
    fn a_firmware_auto_failure_is_kept_in_storage() {
        let storage = Arc::new(Mutex::new(Some(Storage::open_in_memory().unwrap())));
        assert!(firmware_auto_failure(&storage).is_none());
        remember_firmware_auto_failure(&storage, "1.2.3");
        let failed = firmware_auto_failure(&storage).unwrap();
        assert!(!auto_install_due(Some(&failed), "1.2.3", unix_now()));
        assert!(auto_install_due(Some(&failed), "1.2.4", unix_now()));
    }

    use super::{
        auto_install_due, copy_replace, replace_file, resolve_interrupted, AutoFailure, InProgress,
        AUTO_RETRY_AFTER,
    };

    #[test]
    fn a_version_whose_automatic_install_failed_waits_a_day() {
        let failed = AutoFailure {
            version: "1.1.0".to_string(),
            at: 1_000_000,
        };
        let day = AUTO_RETRY_AFTER.as_secs();
        // Nothing failed yet
        assert!(auto_install_due(None, "1.1.0", 1_000_000));
        // The next tick, 15 minutes later: not again
        assert!(!auto_install_due(Some(&failed), "1.1.0", 1_000_000 + 900));
        assert!(!auto_install_due(
            Some(&failed),
            "1.1.0",
            1_000_000 + day - 1
        ));
        assert!(auto_install_due(Some(&failed), "1.1.0", 1_000_000 + day));
        // A newer release is a new attempt
        assert!(auto_install_due(Some(&failed), "1.1.1", 1_000_000 + 900));
        // A clock set back must not block it for ever
        assert!(!auto_install_due(Some(&failed), "1.1.0", 0));
    }

    fn in_progress(component: &str) -> InProgress {
        InProgress {
            component: component.to_string(),
            from: "1.0.0".to_string(),
            to: "1.1.0".to_string(),
        }
    }

    #[test]
    fn an_app_install_the_new_version_survived_is_a_success() {
        // The Windows installer stops the daemon before it can record anything
        let r = resolve_interrupted(&in_progress("app"), "1.1.0");
        assert!(r.ok, "{r:?}");
        assert!(r.sentence().contains("updated from 1.0.0 to 1.1.0"));
    }

    #[test]
    fn an_install_that_left_the_old_version_running_was_interrupted() {
        let r = resolve_interrupted(&in_progress("app"), "1.0.0");
        assert!(!r.ok);
        assert!(r.sentence().contains("interrupted"), "{}", r.sentence());
        assert!(!resolve_interrupted(&in_progress("tosu"), "1.1.0").ok);
    }

    #[test]
    fn a_staged_update_replaces_the_target() {
        let dir = tempfile::tempdir().unwrap();
        let staged = dir.path().join("staged.AppImage");
        let target = dir.path().join("opad.AppImage");
        std::fs::write(&staged, b"new").unwrap();
        std::fs::write(&target, b"old").unwrap();
        replace_file(&staged, &target).unwrap();
        assert_eq!(std::fs::read(&target).unwrap(), b"new");
    }

    /// The EXDEV fallback: rename cannot be made to cross a filesystem in a
    /// test, so the copy path is exercised directly.
    #[test]
    fn the_cross_filesystem_fallback_copies_and_keeps_the_staged_file() {
        let staging = tempfile::tempdir().unwrap();
        let install = tempfile::tempdir().unwrap();
        let staged = staging.path().join("opad-x86_64.AppImage");
        let target = install.path().join("OPad.AppImage");
        std::fs::write(&staged, b"new").unwrap();
        std::fs::write(&target, b"old").unwrap();

        copy_replace(&staged, &target).unwrap();

        assert_eq!(std::fs::read(&target).unwrap(), b"new");
        assert!(staged.exists(), "the caller removes the staged file");
        assert_eq!(
            std::fs::read_dir(install.path()).unwrap().count(),
            1,
            "no temporary file is left beside the target"
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&target).unwrap().permissions().mode();
            assert_eq!(mode & 0o111, 0o111, "the AppImage must stay executable");
        }
    }

    #[test]
    fn a_failed_copy_leaves_the_old_target() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("OPad.AppImage");
        std::fs::write(&target, b"old").unwrap();
        assert!(copy_replace(&dir.path().join("missing"), &target).is_err());
        assert_eq!(std::fs::read(&target).unwrap(), b"old");
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
    }
}
