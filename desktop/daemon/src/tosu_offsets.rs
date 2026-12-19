//! Gets tosu the offsets of the running osu!lazer when it cannot download
//! them itself (see `opad_tosu::offsets`).
//!
//! Found on 2026-12-19: osu! 2026.1215.0 was four days old, tosu's download
//! from tosu.app was answered by a network that intercepts that host, the
//! second host returned 500, and tosu read nothing until it was restarted,
//! while OPad showed it as connected.
//!
//! The worker reads tosu's output for that failure, downloads the offsets
//! with OPad's own HTTP client, puts them where tosu caches them and restarts
//! tosu, which then loads them without the network. While neither source has
//! them (a lazer released minutes ago), it asks again later.
//!
//! The file is not signed by anyone: tosu takes it over HTTPS from the same
//! upstream, so OPad trusts it no more than tosu already does, and checks it
//! is the version asked for. It is read by tosu as numbers to add to
//! addresses in osu!'s memory; it is not code.

use opad_tosu::offsets::{self, OffsetsNews};
use opad_tosu::TosuSupervisor;
use std::collections::HashMap;
use std::future::Future;
use std::path::PathBuf;
use std::time::Duration;
use tokio::sync::{mpsc, watch};
use tokio::time::Instant;
use tracing::{info, warn};

/// Tried again this often while no source has the offsets, for the first
/// [`EAGER_TRIES`] tries, then every [`PATIENT_RETRY`]
const EAGER_RETRY: Duration = Duration::from_secs(10 * 60);
const EAGER_TRIES: u32 = 6;
const PATIENT_RETRY: Duration = Duration::from_secs(60 * 60);

/// tosu failing again for a version it was just handed is not answered with
/// another restart for this long: it would restart tosu in a loop
const SUPPLIED_RECENTLY: Duration = Duration::from_secs(60 * 60);

/// The side that reads tosu's output
#[derive(Clone)]
pub struct OffsetsFeed(mpsc::UnboundedSender<OffsetsNews>);

impl OffsetsFeed {
    /// One line of tosu's output, ANSI stripped
    pub fn line(&self, line: &str) {
        if let Some(news) = offsets::news(line) {
            let _ = self.0.send(news);
        }
    }
}

pub struct OffsetsWorker {
    rx: mpsc::UnboundedReceiver<OffsetsNews>,
    missing_tx: watch::Sender<Option<String>>,
}

/// The feed for tosu's output, the worker to [`OffsetsWorker::spawn`] once
/// the supervisor exists, and the osu! version tosu has no offsets for
/// (`None` while it has them).
pub fn channel() -> (OffsetsFeed, OffsetsWorker, watch::Receiver<Option<String>>) {
    let (tx, rx) = mpsc::unbounded_channel();
    let (missing_tx, missing_rx) = watch::channel(None);
    (
        OffsetsFeed(tx),
        OffsetsWorker { rx, missing_tx },
        missing_rx,
    )
}

impl OffsetsWorker {
    /// Runs for as long as the daemon does, on the tosu `supervisor` runs
    pub fn spawn(self, supervisor: TosuSupervisor) {
        let picked = supervisor.clone();
        let cache_dir = move || {
            opad_tosu::find_tosu(picked.custom().as_deref())
                .and_then(|(bin, _)| offsets::cache_dir(&bin))
        };
        tokio::spawn(self.run(cache_dir, download, move || supervisor.restart()));
    }

    /// The loop, with the cache directory, the download and the restart
    /// passed in so a test runs it without a network or a tosu
    async fn run<F, Fut>(
        mut self,
        cache_dir: impl Fn() -> Option<PathBuf>,
        fetch: F,
        restart: impl Fn(),
    ) where
        F: Fn(String) -> Fut,
        Fut: Future<Output = Result<Vec<u8>, String>>,
    {
        // The version tosu waits for, and how often it was asked for
        let mut wanted: Option<(String, u32)> = None;
        let mut supplied: HashMap<String, Instant> = HashMap::new();
        loop {
            let retry = match &wanted {
                Some((_, tries)) if *tries >= EAGER_TRIES => PATIENT_RETRY,
                _ => EAGER_RETRY,
            };
            let news = tokio::select! {
                news = self.rx.recv() => match news {
                    Some(news) => Some(news),
                    None => return,
                },
                _ = tokio::time::sleep(retry), if wanted.is_some() => None,
            };
            match news {
                Some(OffsetsNews::Settled) => {
                    wanted = None;
                    self.missing_tx.send_replace(None);
                    continue;
                }
                Some(OffsetsNews::Missing(version)) => {
                    self.missing_tx.send_replace(Some(version.clone()));
                    if supplied
                        .get(&version)
                        .is_some_and(|at| at.elapsed() < SUPPLIED_RECENTLY)
                    {
                        warn!(
                            "tosu still has no offsets for osu! {version} after OPad put them in its cache; leaving it"
                        );
                        wanted = None;
                        continue;
                    }
                    if wanted.as_ref().map(|(v, _)| v) != Some(&version) {
                        wanted = Some((version, 0));
                    }
                }
                None => {}
            }
            let Some((version, tries)) = wanted.as_mut() else {
                continue;
            };
            *tries += 1;
            let Some(dir) = cache_dir() else {
                warn!("Cannot tell where tosu keeps its offsets; osu! {version} stays unread");
                wanted = None;
                continue;
            };
            match fetch(version.clone()).await {
                Ok(bytes) => {
                    let file = offsets::cache_file(&dir, version);
                    let written = std::fs::create_dir_all(&dir)
                        .and_then(|()| opad_update::download::write_atomic(&file, &bytes));
                    match written {
                        Ok(()) => {
                            info!(
                                "tosu could not download the offsets of osu! {version}; OPad put them in {} and restarts tosu",
                                file.display()
                            );
                            supplied.insert(version.clone(), Instant::now());
                            restart();
                        }
                        Err(e) => warn!(
                            "Could not write the offsets of osu! {version} to {}: {e}",
                            file.display()
                        ),
                    }
                    wanted = None;
                }
                Err(e) => warn!(
                    "tosu has no offsets for osu! {version} and OPad could not get them either ({e}); trying again later"
                ),
            }
        }
    }
}

/// The offsets of `version` from the first source that has them
async fn download(version: String) -> Result<Vec<u8>, String> {
    use opad_update::http::{Fetched, Http};
    let http = Http::new().map_err(|e| e.to_string())?;
    let mut errors = Vec::new();
    for url in offsets::sources(&version) {
        match http.get(&url, None, offsets::MAX_BYTES).await {
            Ok(Fetched::Body { bytes, .. }) => match offsets::check(&bytes, &version) {
                Ok(()) => return Ok(bytes),
                Err(e) => errors.push(format!("{url}: {e}")),
            },
            Ok(Fetched::NotModified) => errors.push(format!("{url}: 304 without a cached copy")),
            Err(e) => errors.push(e.to_string()),
        }
    }
    Err(errors.join("; "))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU32, Ordering};
    use std::sync::Arc;

    const VERSION: &str = "2026.1215.0";
    const FILE: &[u8] = br#"{"OsuVersion":"2026.1215.0"}"#;

    fn failure() -> String {
        format!("00:02:42.531  Failed to fetch offsets for {VERSION}, report to devs: https://x")
    }

    /// Lets the worker task run until it waits again
    async fn settle() {
        for _ in 0..20 {
            tokio::task::yield_now().await;
        }
    }

    #[tokio::test(start_paused = true)]
    async fn the_offsets_tosu_could_not_get_land_in_its_cache_and_tosu_restarts() {
        let dir = tempfile::tempdir().unwrap();
        let cache = dir.path().join("tosu");
        let (feed, worker, missing) = channel();
        let restarts = Arc::new(AtomicU32::new(0));
        let (found, counted) = (cache.clone(), restarts.clone());
        tokio::spawn(worker.run(
            move || Some(found.clone()),
            |version| async move {
                assert_eq!(version, VERSION);
                Ok(FILE.to_vec())
            },
            move || {
                counted.fetch_add(1, Ordering::SeqCst);
            },
        ));

        feed.line("00:02:42.172  Detected osu! version: 2026.1215.0");
        feed.line(&failure());
        settle().await;
        assert_eq!(std::fs::read(cache.join("2026.1215.0.json")).unwrap(), FILE);
        assert_eq!(restarts.load(Ordering::SeqCst), 1);
        assert_eq!(missing.borrow().as_deref(), Some(VERSION));

        // The restarted tosu loads them, and nothing is missing any more
        feed.line("00:00:00.190  Starting tosu");
        feed.line("00:00:01.439  Loaded offsets from cache for version 2026.1215.0");
        settle().await;
        assert_eq!(*missing.borrow(), None);
        assert_eq!(restarts.load(Ordering::SeqCst), 1);
    }

    #[tokio::test(start_paused = true)]
    async fn offsets_no_source_has_yet_are_asked_for_again_later() {
        let dir = tempfile::tempdir().unwrap();
        let cache = dir.path().join("tosu");
        let (feed, worker, missing) = channel();
        let tries = Arc::new(AtomicU32::new(0));
        let restarts = Arc::new(AtomicU32::new(0));
        let (found, tried, counted) = (cache.clone(), tries.clone(), restarts.clone());
        tokio::spawn(worker.run(
            move || Some(found.clone()),
            move |_| {
                let n = tried.fetch_add(1, Ordering::SeqCst);
                async move {
                    if n < 2 {
                        Err("they are the offsets of osu! 2026.1117.0".to_string())
                    } else {
                        Ok(FILE.to_vec())
                    }
                }
            },
            move || {
                counted.fetch_add(1, Ordering::SeqCst);
            },
        ));

        feed.line(&failure());
        settle().await;
        assert_eq!(tries.load(Ordering::SeqCst), 1);
        assert_eq!(restarts.load(Ordering::SeqCst), 0);
        assert!(!cache.join("2026.1215.0.json").exists());

        tokio::time::sleep(EAGER_RETRY + Duration::from_secs(1)).await;
        settle().await;
        assert_eq!(tries.load(Ordering::SeqCst), 2);
        assert_eq!(missing.borrow().as_deref(), Some(VERSION));

        tokio::time::sleep(EAGER_RETRY + Duration::from_secs(1)).await;
        settle().await;
        assert_eq!(tries.load(Ordering::SeqCst), 3);
        assert!(cache.join("2026.1215.0.json").exists());
        assert_eq!(restarts.load(Ordering::SeqCst), 1);

        // Done: no further tries
        tokio::time::sleep(PATIENT_RETRY * 2).await;
        settle().await;
        assert_eq!(tries.load(Ordering::SeqCst), 3);
    }

    #[tokio::test(start_paused = true)]
    async fn a_tosu_that_fails_again_right_after_is_not_restarted_in_a_loop() {
        let dir = tempfile::tempdir().unwrap();
        let cache = dir.path().join("tosu");
        let (feed, worker, missing) = channel();
        let restarts = Arc::new(AtomicU32::new(0));
        let (found, counted) = (cache.clone(), restarts.clone());
        tokio::spawn(worker.run(
            move || Some(found.clone()),
            |_| async { Ok(FILE.to_vec()) },
            move || {
                counted.fetch_add(1, Ordering::SeqCst);
            },
        ));

        for _ in 0..3 {
            feed.line(&failure());
            settle().await;
            feed.line("Starting tosu");
            settle().await;
        }
        assert_eq!(restarts.load(Ordering::SeqCst), 1);

        // It still says so, though
        feed.line(&failure());
        settle().await;
        assert_eq!(missing.borrow().as_deref(), Some(VERSION));

        // An hour on it is worth one more try
        tokio::time::sleep(SUPPLIED_RECENTLY + Duration::from_secs(1)).await;
        feed.line(&failure());
        settle().await;
        assert_eq!(restarts.load(Ordering::SeqCst), 2);
    }

    #[tokio::test(start_paused = true)]
    async fn another_osu_or_tosu_starting_over_stops_the_retries() {
        let dir = tempfile::tempdir().unwrap();
        let cache = dir.path().join("tosu");
        let (feed, worker, missing) = channel();
        let tries = Arc::new(AtomicU32::new(0));
        let (found, tried) = (cache.clone(), tries.clone());
        tokio::spawn(worker.run(
            move || Some(found.clone()),
            move |_| {
                tried.fetch_add(1, Ordering::SeqCst);
                async { Err("nothing yet".to_string()) }
            },
            || {},
        ));

        feed.line(&failure());
        settle().await;
        assert_eq!(tries.load(Ordering::SeqCst), 1);
        feed.line("Detected osu! version: 2026.1220.0");
        settle().await;
        assert_eq!(*missing.borrow(), None);
        tokio::time::sleep(PATIENT_RETRY * 3).await;
        settle().await;
        assert_eq!(tries.load(Ordering::SeqCst), 1);
    }
}
