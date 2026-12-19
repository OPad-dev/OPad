//! The offsets tosu reads osu!lazer's memory with.
//!
//! tosu carries the offsets of one lazer version, the newest when it was
//! built. For any other version it downloads `<version>.json` from tosu.app
//! (then osuck.net) into its cache, once, when it finds osu!
//! (`packages/tosu/src/instances/lazerInstance.ts`). When both downloads fail
//! it logs one line and reads nothing until it is started again: its socket
//! stays connected and every value stays empty. A newer tosu does not avoid
//! this, as lazer updates more often than tosu is released.
//!
//! This module is what the daemon needs to notice that line and put the file
//! in tosu's cache itself (`opad-daemon`'s `tosu_offsets`): no IO here.

use std::path::{Path, PathBuf};

/// tosu's own offsets file in its repository: those of the newest lazer
/// only, so it helps exactly when osu! is up to date, the usual case.
pub const UPSTREAM_OFFSETS_URL: &str =
    "https://raw.githubusercontent.com/tosuapp/tosu/master/packages/tosu/src/assets/offsets.json";

/// An offsets file is under 10 kB; this bounds a broken answer
pub const MAX_BYTES: u64 = 256 * 1024;

/// What a line of tosu's output says about its offsets
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OffsetsNews {
    /// tosu has no offsets for this osu! version and could not download them
    Missing(String),
    /// tosu started over or has its offsets: whatever was missing no longer is
    Settled,
}

/// tosu's wording, v4.26.2 to v4.27.0 (`lazerInstance.ts`, `index.ts`)
const MISSING: &[&str] = &[
    "Failed to fetch offsets for ",
    "Offsets not found for osu! version ",
];
const SETTLED: &[&str] = &[
    "Loaded offsets from cache for version",
    "Successfully retrieved offsets for version",
    "Detected osu! version:",
    "Starting tosu",
];

/// Reads one line of tosu's output (ANSI already stripped)
pub fn news(line: &str) -> Option<OffsetsNews> {
    for marker in MISSING {
        if let Some((_, rest)) = line.split_once(marker) {
            let version = rest
                .split(|c: char| c == ',' || c.is_whitespace())
                .next()
                .unwrap_or("");
            return is_version(version).then(|| OffsetsNews::Missing(version.to_string()));
        }
    }
    SETTLED
        .iter()
        .any(|marker| line.contains(marker))
        .then_some(OffsetsNews::Settled)
}

/// An osu! version as tosu reports it ("2026.1215.0"). It becomes part of a
/// URL and of a file name, so nothing else is let through.
pub fn is_version(version: &str) -> bool {
    !version.is_empty()
        && version.len() <= 32
        && version.starts_with(|c: char| c.is_ascii_digit())
        && version
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-')
        && !version.contains("..")
}

/// Where to ask for a version's offsets, in order. The first has only the
/// newest lazer's; the second is where tosu itself asks, tried again here
/// because it may answer later than the one time tosu tries it.
pub fn sources(version: &str) -> [String; 2] {
    [
        UPSTREAM_OFFSETS_URL.to_string(),
        format!("https://tosu.app/offsets/{version}.json"),
    ]
}

/// Whether `bytes` are the offsets of `version`: a JSON object whose
/// `OsuVersion` is that version, which is also what tosu checks before it
/// uses a file.
pub fn check(bytes: &[u8], version: &str) -> Result<(), String> {
    let json: serde_json::Value =
        serde_json::from_slice(bytes).map_err(|e| format!("not JSON: {e}"))?;
    match json.get("OsuVersion").and_then(|v| v.as_str()) {
        Some(found) if found == version => Ok(()),
        Some(found) => Err(format!("they are the offsets of osu! {found}")),
        None => Err("no OsuVersion in it".to_string()),
    }
}

/// tosu's cache directory (its `getCachePath`): `$XDG_CACHE_HOME/tosu` on
/// Linux, `.cache` beside the binary elsewhere.
pub fn cache_dir(bin: &Path) -> Option<PathBuf> {
    if cfg!(target_os = "linux") {
        dirs::cache_dir().map(|d| d.join("tosu"))
    } else {
        bin.parent().map(|d| d.join(".cache"))
    }
}

/// The file tosu loads a version's offsets from
pub fn cache_file(cache_dir: &Path, version: &str) -> PathBuf {
    cache_dir.join(format!("{version}.json"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_failure_line_names_the_osu_version() {
        // As tosu v4.26.2 printed it on 2026-12-19, colours stripped
        let line = "4.26.2  ┃  00:02:42.531  Failed to fetch offsets for 2026.1215.0, report to devs: https://discord.gg/WX7BTs8kwh";
        assert_eq!(
            news(line),
            Some(OffsetsNews::Missing("2026.1215.0".to_string()))
        );
        assert_eq!(
            news("Offsets not found for osu! version 2026.1215.0"),
            Some(OffsetsNews::Missing("2026.1215.0".to_string()))
        );
    }

    #[test]
    fn a_failure_line_without_a_usable_version_is_not_acted_on() {
        assert_eq!(news("Failed to fetch offsets for , report to devs"), None);
        assert_eq!(
            news("Failed to fetch offsets for ../../etc/passwd, report"),
            None
        );
        assert_eq!(news("Failed to fetch offsets for a/b, report"), None);
    }

    #[test]
    fn offsets_found_or_a_fresh_start_settle_it() {
        for line in [
            "4.26.2  ┃  00:00:01.439  Loaded offsets from cache for version 2026.1215.0",
            "Successfully retrieved offsets for version 2026.1215.0",
            "4.26.2  ┃  00:00:01.439  Detected osu! version: 2026.1215.0",
            "4.26.2  ┃  00:00:00.190  Starting tosu",
        ] {
            assert_eq!(news(line), Some(OffsetsNews::Settled), "{line}");
        }
        // The attempt that precedes the failure line is neither
        assert_eq!(
            news("Error fetching offsets from tosu.app: fetch failed"),
            None
        );
        assert_eq!(news("lazer Scanning memory..."), None);
    }

    #[test]
    fn only_the_offsets_of_the_version_asked_for_pass() {
        let ours = br#"{"OsuVersion":"2026.1215.0","osu.Game.OsuGame":{"osuLogo":1616}}"#;
        assert!(check(ours, "2026.1215.0").is_ok());
        assert!(check(ours, "2026.1117.0")
            .unwrap_err()
            .contains("2026.1215.0"));
        assert!(check(b"<html>blocked</html>", "2026.1215.0").is_err());
        assert!(check(b"{}", "2026.1215.0").is_err());
    }

    #[test]
    fn the_cache_file_is_named_after_the_version() {
        assert_eq!(
            cache_file(Path::new("/c/tosu"), "2026.1215.0"),
            Path::new("/c/tosu/2026.1215.0.json")
        );
        assert!(sources("2026.1215.0")[1].ends_with("/offsets/2026.1215.0.json"));
    }
}
