//! The report a person sends with a bug: one `.zip` that a GitHub issue takes
//! as an attachment (Troubleshooting, Report). In it: `report.json` (the app,
//! the pad, its settings and the latest log lines, troubleshooting.rs),
//! `summary.txt` (the same facts in a few lines) and, when the pad ran the
//! debug firmware, `he-debug.log`: what the daemon kept of the pad's own
//! record of every press (desktop/daemon/src/he_debug_log.rs).
//!
//! The archive is written here rather than by a crate: it needs nothing but
//! deflate, which the tree already has (flate2, through png), and it is read
//! back by the tests.

use std::io::{Read, Seek, SeekFrom, Write};
use std::path::Path;

/// The most debug log a report carries, from its end. GitHub takes
/// attachments up to 25 MB, and the log is text that packs well: a real one
/// of 1.7 MB deflated to 11 % of its size.
pub const DEBUG_LOG_MAX: u64 = 40 * 1024 * 1024;

/// The bug form, where the report is attached
/// (.github/ISSUE_TEMPLATE/bug_report.yml)
const NEW_ISSUE: &str = "https://github.com/OPad-dev/OPad/issues/new?template=bug_report.yml";

/// A `.zip` holding `files` (name, bytes), deflated. No zip64: a report is
/// tens of megabytes at most.
pub fn zip(files: &[(&str, &[u8])], modified: chrono::NaiveDateTime) -> Vec<u8> {
    use chrono::{Datelike, Timelike};
    // MS-DOS date and time, which is what the format stores
    let time =
        ((modified.hour() << 11) | (modified.minute() << 5) | (modified.second() / 2)) as u16;
    let date = ((modified.year().clamp(1980, 2107) as u32 - 1980) << 9
        | (modified.month() << 5)
        | modified.day()) as u16;

    let mut out = Vec::new();
    let mut directory = Vec::new();
    for (name, bytes) in files {
        let mut crc = flate2::Crc::new();
        crc.update(bytes);
        let mut deflate =
            flate2::write::DeflateEncoder::new(Vec::new(), flate2::Compression::default());
        // Writing to a Vec cannot fail
        let _ = deflate.write_all(bytes);
        let packed = deflate.finish().unwrap_or_default();

        let offset = out.len() as u32;
        // What the local header and the directory entry have in common
        let mut common = Vec::new();
        common.extend_from_slice(&20u16.to_le_bytes()); // needs: deflate
        common.extend_from_slice(&0x0800u16.to_le_bytes()); // names are UTF-8
        common.extend_from_slice(&8u16.to_le_bytes()); // method: deflate
        common.extend_from_slice(&time.to_le_bytes());
        common.extend_from_slice(&date.to_le_bytes());
        common.extend_from_slice(&crc.sum().to_le_bytes());
        common.extend_from_slice(&(packed.len() as u32).to_le_bytes());
        common.extend_from_slice(&(bytes.len() as u32).to_le_bytes());
        common.extend_from_slice(&(name.len() as u16).to_le_bytes());
        common.extend_from_slice(&0u16.to_le_bytes()); // no extra field

        out.extend_from_slice(&0x0403_4b50u32.to_le_bytes());
        out.extend_from_slice(&common);
        out.extend_from_slice(name.as_bytes());
        out.extend_from_slice(&packed);

        directory.extend_from_slice(&0x0201_4b50u32.to_le_bytes());
        directory.extend_from_slice(&20u16.to_le_bytes()); // made by: plain 2.0
        directory.extend_from_slice(&common);
        directory.extend_from_slice(&0u16.to_le_bytes()); // no comment
        directory.extend_from_slice(&0u16.to_le_bytes()); // disk 0
        directory.extend_from_slice(&0u16.to_le_bytes()); // internal attributes
        directory.extend_from_slice(&0u32.to_le_bytes()); // external attributes
        directory.extend_from_slice(&offset.to_le_bytes());
        directory.extend_from_slice(name.as_bytes());
    }

    let directory_at = out.len() as u32;
    out.extend_from_slice(&directory);
    out.extend_from_slice(&0x0605_4b50u32.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes()); // this disk
    out.extend_from_slice(&0u16.to_le_bytes()); // the directory's disk
    out.extend_from_slice(&(files.len() as u16).to_le_bytes());
    out.extend_from_slice(&(files.len() as u16).to_le_bytes());
    out.extend_from_slice(&(directory.len() as u32).to_le_bytes());
    out.extend_from_slice(&directory_at.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes()); // no comment
    out
}

/// The last `max` bytes of `path`, from the start of a line. `None` when the
/// file is missing or empty.
fn tail(path: &Path, max: u64) -> Option<Vec<u8>> {
    let mut file = std::fs::File::open(path).ok()?;
    let len = file.metadata().ok()?.len();
    if len == 0 || max == 0 {
        return None;
    }
    // One byte before the cut says whether it landed on the start of a line
    let from = len.saturating_sub(max).saturating_sub(1);
    file.seek(SeekFrom::Start(from)).ok()?;
    let mut bytes = Vec::with_capacity((len - from) as usize);
    file.read_to_end(&mut bytes).ok()?;
    if len > max {
        // Drop the line the cut is in (or just the newline before it)
        let line = bytes.iter().position(|b| *b == b'\n').map_or(0, |i| i + 1);
        bytes.drain(..line);
    }
    (!bytes.is_empty()).then_some(bytes)
}

/// The end of the debug log in `dir`, at most `max` bytes: the current file
/// and, while there is room, the end of the one before it (the daemon keeps
/// one, `he-debug.log.1`). `None` when the pad never ran the debug firmware
/// on this PC.
pub fn debug_log(dir: &Path, max: u64) -> Option<Vec<u8>> {
    let current = tail(&dir.join("he-debug.log"), max).unwrap_or_default();
    let room = max.saturating_sub(current.len() as u64);
    let mut log = tail(&dir.join("he-debug.log.1"), room).unwrap_or_default();
    log.extend_from_slice(&current);
    (!log.is_empty()).then_some(log)
}

/// How much debug log there is to send, for the Report tab
pub fn debug_log_bytes(dir: &Path) -> u64 {
    ["he-debug.log", "he-debug.log.1"]
        .iter()
        .filter_map(|f| std::fs::metadata(dir.join(f)).ok())
        .map(|m| m.len())
        .sum()
}

/// `2.4 MB`, `310 KB`
pub fn human_size(bytes: u64) -> String {
    if bytes >= 1024 * 1024 {
        format!("{:.1} MB", bytes as f64 / (1024.0 * 1024.0))
    } else {
        format!("{} KB", bytes.div_ceil(1024))
    }
}

/// The facts a bug report starts from, in a few lines: what `Copy summary`
/// puts on the clipboard, what the bug form is opened with, and
/// `summary.txt` in the archive
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Summary {
    pub app: String,
    pub os: String,
    pub service_running: bool,
    pub pad_connected: bool,
    pub firmware: Option<String>,
    pub slot: Option<String>,
    pub board: Option<String>,
    /// `InputModule::label`
    pub module: Option<String>,
    pub keys: u32,
    /// Extra lines, each a whole sentence (HE calibration, HE health)
    pub notes: Vec<String>,
}

impl Summary {
    pub fn text(&self) -> String {
        let mut out = format!("OPad {} on {}\n", self.app, self.os);
        out += &format!(
            "Service: {}\n",
            if self.service_running {
                "running"
            } else {
                "not running"
            }
        );
        match (&self.firmware, self.pad_connected) {
            (Some(fw), true) => {
                out += &format!(
                    "Pad: firmware {fw}{}, slot {}, board {}\n",
                    if fw.ends_with(opad_update::firmware::DEBUG_SUFFIX) {
                        " (debug firmware)"
                    } else {
                        ""
                    },
                    self.slot.as_deref().unwrap_or("unknown"),
                    self.board.as_deref().unwrap_or("unknown"),
                );
                out += &format!(
                    "Input: {}, {} keys\n",
                    self.module.as_deref().unwrap_or("unknown"),
                    self.keys
                );
            }
            _ => out += "Pad: not connected\n",
        }
        for note in &self.notes {
            out += note;
            out.push('\n');
        }
        out
    }

    /// The bug form's "Input module" choice for this pad
    fn form_module(&self) -> &'static str {
        match self.module.as_deref() {
            Some(m) if m.starts_with("Hall Effect V3") => "Hall Effect V3",
            Some(m) if m.starts_with("MX V3") => "MX V3",
            Some("no module") => "Other / hand-wired",
            _ => "Don't know",
        }
    }

    /// The bug form with what the app knows already filled in
    pub fn issue_url(&self) -> String {
        format!(
            "{NEW_ISSUE}&status={}&module={}&os={}",
            percent(&self.text()),
            percent(self.form_module()),
            percent(&self.os),
        )
    }
}

/// Percent-encoding for a query value
fn percent(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char)
            }
            _ => out += &format!("%{b:02X}"),
        }
    }
    out
}

/// What goes in the archive: `report.json`, `summary.txt` and the debug log
/// when there is one
pub fn archive(report_json: &str, summary: &Summary, debug_log: Option<&[u8]>) -> Vec<u8> {
    let summary = summary.text();
    let mut files: Vec<(&str, &[u8])> = vec![
        ("summary.txt", summary.as_bytes()),
        ("report.json", report_json.as_bytes()),
    ];
    if let Some(log) = debug_log {
        files.push(("he-debug.log", log));
    }
    zip(&files, chrono::Local::now().naive_local())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Reads an archive back by its directory, checking every size and CRC
    fn unzip(bytes: &[u8]) -> Vec<(String, Vec<u8>)> {
        let u16_at = |i: usize| u16::from_le_bytes([bytes[i], bytes[i + 1]]) as usize;
        let u32_at = |i: usize| u32::from_le_bytes(bytes[i..i + 4].try_into().unwrap()) as usize;
        let end = bytes.len() - 22;
        assert_eq!(u32_at(end), 0x0605_4b50, "end of central directory");
        let count = u16_at(end + 10);
        assert_eq!(u16_at(end + 8), count);
        let mut at = u32_at(end + 16);
        assert_eq!(
            at + u32_at(end + 12),
            end,
            "the directory ends at its end record"
        );

        let mut files = Vec::new();
        for _ in 0..count {
            assert_eq!(u32_at(at), 0x0201_4b50, "directory entry");
            assert_eq!(u16_at(at + 10), 8, "deflate");
            let (crc, packed, size) = (u32_at(at + 16), u32_at(at + 20), u32_at(at + 24));
            let (name_len, local) = (u16_at(at + 28), u32_at(at + 42));
            let name = String::from_utf8(bytes[at + 46..at + 46 + name_len].to_vec()).unwrap();
            at += 46 + name_len + u16_at(at + 30) + u16_at(at + 32);

            assert_eq!(u32_at(local), 0x0403_4b50, "local header");
            assert_eq!(
                (u32_at(local + 14), u32_at(local + 18), u32_at(local + 22)),
                (crc, packed, size),
                "the local header agrees with the directory"
            );
            let data = local + 30 + u16_at(local + 26) + u16_at(local + 28);
            assert_eq!(&bytes[local + 30..local + 30 + name_len], name.as_bytes());
            let mut content = Vec::new();
            flate2::read::DeflateDecoder::new(&bytes[data..data + packed])
                .read_to_end(&mut content)
                .unwrap();
            assert_eq!(content.len(), size);
            let mut check = flate2::Crc::new();
            check.update(&content);
            assert_eq!(check.sum() as usize, crc, "{name}");
            files.push((name, content));
        }
        assert_eq!(at, end);
        files
    }

    fn when() -> chrono::NaiveDateTime {
        chrono::NaiveDate::from_ymd_opt(2026, 12, 2)
            .unwrap()
            .and_hms_opt(22, 30, 14)
            .unwrap()
    }

    #[test]
    fn an_archive_reads_back_as_the_files_it_was_given() {
        let log =
            "2026-12-02 22:31:43.364 INFO  he.hdr   [ 721 ms] fw 1.0.0+hedebug\n".repeat(4000);
        let files: Vec<(&str, &[u8])> = vec![
            ("summary.txt", b"OPad 1.0.0 on linux\n"),
            ("report.json", b"{}"),
            ("he-debug.log", log.as_bytes()),
            ("empty.txt", b""),
        ];
        let bytes = zip(&files, when());
        assert!(
            bytes.len() < log.len() / 5,
            "the log is deflated: {} of {}",
            bytes.len(),
            log.len()
        );
        let back = unzip(&bytes);
        assert_eq!(back.len(), files.len());
        for ((name, content), (back_name, back_content)) in files.iter().zip(&back) {
            assert_eq!(name, back_name);
            assert_eq!(content, &back_content.as_slice());
        }
        // 2026-12-02 22:30:14 as MS-DOS date and time, in the first header
        assert_eq!(
            u16::from_le_bytes([bytes[10], bytes[11]]),
            (22 << 11) | (30 << 5) | 7
        );
        assert_eq!(
            u16::from_le_bytes([bytes[12], bytes[13]]),
            (46 << 9) | (12 << 5) | 2
        );
    }

    #[test]
    fn a_report_carries_the_end_of_the_debug_log_from_a_whole_line() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(debug_log(dir.path(), 1000), None, "normal firmware: no log");
        assert_eq!(debug_log_bytes(dir.path()), 0);

        std::fs::write(
            dir.path().join("he-debug.log"),
            "line one\nline two\nline three\n",
        )
        .unwrap();
        assert_eq!(debug_log_bytes(dir.path()), 29);
        // All of it when it fits
        assert_eq!(
            debug_log(dir.path(), 1000).unwrap(),
            b"line one\nline two\nline three\n"
        );
        // Its end otherwise, never from the middle of a line
        assert_eq!(debug_log(dir.path(), 14).unwrap(), b"line three\n");
        assert_eq!(debug_log(dir.path(), 11).unwrap(), b"line three\n");

        // The file before it fills what room is left, older lines first
        std::fs::write(dir.path().join("he-debug.log.1"), "old one\nold two\n").unwrap();
        assert_eq!(
            debug_log(dir.path(), 29 + 8).unwrap(),
            b"old two\nline one\nline two\nline three\n"
        );
        assert_eq!(
            debug_log(dir.path(), 29).unwrap(),
            b"line one\nline two\nline three\n"
        );
    }

    #[test]
    fn the_archive_has_the_log_only_when_there_is_one() {
        let summary = Summary {
            app: "1.0.0".to_string(),
            os: "linux x86_64".to_string(),
            ..Default::default()
        };
        let names =
            |bytes: &[u8]| -> Vec<String> { unzip(bytes).into_iter().map(|(n, _)| n).collect() };
        assert_eq!(
            names(&archive("{}", &summary, None)),
            ["summary.txt", "report.json"]
        );
        let with_log = archive("{}", &summary, Some(b"he.edge\n"));
        assert_eq!(
            names(&with_log),
            ["summary.txt", "report.json", "he-debug.log"]
        );
        assert_eq!(unzip(&with_log)[0].1, summary.text().as_bytes());
    }

    #[test]
    fn the_summary_says_what_a_bug_report_starts_from() {
        let mut s = Summary {
            app: "1.0.0-rc.10".to_string(),
            os: "linux x86_64".to_string(),
            service_running: true,
            pad_connected: true,
            firmware: Some("1.0.0-rc.4+hedebug".to_string()),
            slot: Some("ota_1".to_string()),
            board: Some("waveshare_esp32s3_touch_lcd_2".to_string()),
            module: Some("Hall Effect V3 module".to_string()),
            keys: 3,
            notes: vec!["HE calibrated: K1 K2 K3".to_string()],
        };
        let text = s.text();
        assert_eq!(
            text,
            "OPad 1.0.0-rc.10 on linux x86_64\n\
             Service: running\n\
             Pad: firmware 1.0.0-rc.4+hedebug (debug firmware), slot ota_1, board waveshare_esp32s3_touch_lcd_2\n\
             Input: Hall Effect V3 module, 3 keys\n\
             HE calibrated: K1 K2 K3\n"
        );
        let url = s.issue_url();
        assert!(url.starts_with(NEW_ISSUE), "{url}");
        assert!(
            url.contains("&module=Hall%20Effect%20V3&os=linux%20x86_64"),
            "{url}"
        );
        assert!(
            url.contains("status=OPad%201.0.0-rc.10%20on%20linux"),
            "{url}"
        );
        assert!(!url.contains(' ') && !url.contains('\n'));

        s.pad_connected = false;
        s.module = Some("MX V3 module".to_string());
        assert!(s.text().contains("Pad: not connected"));
        assert!(s.issue_url().contains("&module=MX%20V3&"));
        s.module = None;
        assert!(s.issue_url().contains("&module=Don%27t%20know&"));
    }

    #[test]
    fn sizes_read_as_a_person_would_say_them() {
        assert_eq!(human_size(0), "0 KB");
        assert_eq!(human_size(1), "1 KB");
        assert_eq!(human_size(310 * 1024), "310 KB");
        assert_eq!(human_size(5 * 1024 * 1024 / 2), "2.5 MB");
    }
}
