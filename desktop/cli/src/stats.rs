use crate::output::{emit, json_mode, not_ok, say, Failure, Fault};
use anyhow::{bail, Context, Result};
use opad_ipc::{send_request, IpcRequest, IpcResponse, IpcStream, TapStatsSnapshot};
use opad_model::tap_rate::{self, TapChannel};

/// `latency`, and `latency reset`
pub(crate) async fn latency(conn: &mut IpcStream, reset: bool) -> Result<()> {
    if reset {
        match send_request(conn, &IpcRequest::ResetLatencyStats).await? {
            IpcResponse::LatencyStatsReset => {
                say!("✓ Latency statistics reset");
                emit(serde_json::json!({ "ok": true }));
            }
            other => return Err(not_ok(conn, other).await),
        }
    } else {
        match send_request(conn, &IpcRequest::GetStatus).await? {
            IpcResponse::Status {
                latency: Some(l), ..
            } if json_mode() => emit(serde_json::to_value(l)?),
            IpcResponse::Status {
                latency: Some(l), ..
            } => {
                say!("=== Key edge -> HID submit latency (device-side) ===");
                say!("Samples:          {}", l.samples);
                say!("p50:              {} µs", l.p50_us);
                say!("p99:              {} µs", l.p99_us);
                say!("p99.9:            {} µs", l.p999_us);
                say!("max:              {} µs", l.max_us);
                say!(
                    "Deferred reports: {} (waited for the next USB poll, then sent)",
                    l.deferred_reports
                );
            }
            IpcResponse::Status {
                latency: None,
                device_connected: false,
                ..
            } => {
                return Err(Failure {
                    fault: Fault::NoPad,
                    message: "No latency data: the pad is not connected".into(),
                }
                .into());
            }
            IpcResponse::Status { latency: None, .. } => {
                say!("No latency data yet (device not connected, or old firmware)");
                emit(serde_json::Value::Null);
            }
            other => bail!("Unexpected response from daemon: {:?}", other),
        }
    }
    Ok(())
}

/// `stats`
pub(crate) async fn tap_stats(conn: &mut IpcStream, period: Option<u32>) -> Result<()> {
    let request = match period {
        Some(days) => {
            tap_rate::validate_history_days(days).map_err(anyhow::Error::msg)?;
            IpcRequest::SetTapHistoryPeriod { days }
        }
        None => IpcRequest::GetTapStats,
    };
    let resp = send_request(conn, &request)
        .await
        .context("The daemon did not answer")?;
    match resp {
        IpcResponse::TapStats(snapshot) if json_mode() => emit(serde_json::to_value(&snapshot)?),
        IpcResponse::TapStats(snapshot) => print!("{}", format_tap_stats(&snapshot)),
        IpcResponse::Error(e) => bail!("{}", e),
        other => bail!("Unexpected response from daemon: {:?}", other),
    }
    Ok(())
}

fn fmt_ppm(ppm: Option<f64>) -> String {
    match ppm.filter(|p| p.is_finite()) {
        Some(p) => format!("{:.0}", p),
        None => "-".into(),
    }
}

/// `opadctl stats`: the live or last attempt, then the history
fn format_tap_stats(s: &TapStatsSnapshot) -> String {
    use std::fmt::Write;
    let mut out = String::new();
    let (attempt, live) = match (&s.current, &s.last) {
        (Some(a), _) => (Some(a), true),
        (None, Some(a)) => (Some(a), false),
        (None, None) => (None, false),
    };
    match attempt {
        Some(a) => {
            let _ = writeln!(
                out,
                "=== {} (KPM) ===",
                if live {
                    "Current attempt, live"
                } else {
                    "Last attempt"
                }
            );
            let map = &a.beatmap;
            if !map.title.is_empty() {
                let mut line = if map.artist.is_empty() {
                    map.title.clone()
                } else {
                    format!("{} - {}", map.artist, map.title)
                };
                if !map.difficulty.is_empty() {
                    let _ = write!(line, " [{}]", map.difficulty);
                }
                if let Some(mods) = map.mods.as_deref().filter(|m| !m.is_empty()) {
                    let _ = write!(line, " +{mods}");
                }
                let _ = writeln!(out, "Map:      {line}");
            }
            if let Some(end) = a.ended_at {
                let _ = writeln!(out, "Ended:    {}", end.strftime("%Y-%m-%d %H:%M UTC"));
            }
            if a.replay {
                let _ = writeln!(out, "Replay:   shown only, not saved to the history");
            }
            let _ = writeln!(
                out,
                "AVG:      {} KPM (every press over the song time, breaks included)",
                fmt_ppm(a.song.ppm())
            );
            let _ = writeln!(
                out,
                "PEAK:     {} KPM (fastest 7 presses in a row); best 10 s: {} KPM",
                fmt_ppm(a.combined.peak_ppm),
                fmt_ppm(a.song.peak_ppm)
            );
            let _ = writeln!(
                out,
                "{:<10}{:>9}{:>9}{:>9}{:>10}",
                "", "Current", "Tap avg", "Peak", "Presses"
            );
            for ch in TapChannel::ALL {
                let c = a.channel(ch);
                let _ = writeln!(
                    out,
                    "{:<10}{:>9}{:>9}{:>9}{:>10}",
                    ch.label(),
                    fmt_ppm(c.current_ppm),
                    fmt_ppm(c.average_ppm),
                    fmt_ppm(c.peak_ppm),
                    c.presses
                );
            }
        }
        None => {
            let _ = writeln!(out, "=== Attempt (KPM) ===");
            let _ = writeln!(out, "No attempt yet: play a map with tosu running.");
        }
    }

    let _ = writeln!(
        out,
        "\n=== History: {} ===",
        tap_rate::history_period_label(s.period_days)
    );
    match &s.history {
        Some(h) if h.attempts > 0 => {
            let _ = writeln!(out, "Attempts: {}", h.attempts);
            let _ = writeln!(out, "AVG:      {} KPM", fmt_ppm(h.song_ppm));
            let _ = writeln!(
                out,
                "PEAK:     {} KPM; best 10 s: {} KPM",
                fmt_ppm(h.combined.best_peak_ppm),
                fmt_ppm(h.best_song_peak_ppm)
            );
            let _ = writeln!(
                out,
                "{:<10}{:>9}{:>10}{:>11}{:>10}",
                "", "Tap avg", "Avg peak", "Best peak", "Presses"
            );
            for ch in TapChannel::ALL {
                let c = h.channel(ch);
                let _ = writeln!(
                    out,
                    "{:<10}{:>9}{:>10}{:>11}{:>10}",
                    ch.label(),
                    fmt_ppm(c.average_ppm),
                    fmt_ppm(c.average_peak_ppm),
                    fmt_ppm(c.best_peak_ppm),
                    c.total_presses
                );
            }
        }
        Some(_) => {
            let _ = writeln!(out, "No attempts in this period yet.");
        }
        None => {
            let _ = writeln!(out, "History not available (storage not ready).");
        }
    }
    if s.unsaved_attempts > 0 {
        let _ = writeln!(
            out,
            "{} attempt(s) will be saved when play stops.",
            s.unsaved_attempts
        );
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stats_prints_the_attempt_and_history() {
        use opad_model::tap_rate::{
            AttemptStats, BeatmapRef, ChannelHistory, ChannelStats, TapHistory,
        };
        let empty = format_tap_stats(&TapStatsSnapshot {
            period_days: 30,
            ..Default::default()
        });
        assert!(empty.contains("No attempt yet"), "{empty}");
        assert!(empty.contains("History: Last 30 days"), "{empty}");
        assert!(empty.contains("storage not ready"), "{empty}");

        let ch = |avg: f64, presses| ChannelStats {
            current_ppm: None,
            average_ppm: Some(avg),
            peak_ppm: Some(avg + 20.4),
            presses,
            ..Default::default()
        };
        let snapshot = TapStatsSnapshot {
            current: None,
            last: Some(AttemptStats {
                started_at: "2026-09-29T12:00:00Z".parse().unwrap(),
                ended_at: Some("2026-09-29T12:03:10Z".parse().unwrap()),
                beatmap: BeatmapRef {
                    title: "Blue Zenith".into(),
                    artist: "xi".into(),
                    difficulty: "FOUR DIMENSIONS".into(),
                    ..Default::default()
                },
                k1: ch(100.2, 50),
                k2: ch(99.8, 50),
                combined: ch(200.0, 100),
                song: tap_rate::SongRate {
                    presses: 100,
                    ms: 40_000.0,
                    peak_ppm: Some(212.0),
                },
                replay: false,
            }),
            history: Some(TapHistory {
                period_days: 0,
                attempts: 3,
                combined: ChannelHistory {
                    average_ppm: Some(190.4),
                    best_peak_ppm: Some(251.6),
                    total_presses: 3000,
                    ..Default::default()
                },
                ..Default::default()
            }),
            period_days: 0,
            unsaved_attempts: 2,
        };
        let out = format_tap_stats(&snapshot);
        assert!(out.contains("Last attempt"), "{out}");
        assert!(out.contains("Ended:    2026-09-29 12:03 UTC"), "{out}");
        assert!(out.contains("xi - Blue Zenith [FOUR DIMENSIONS]"), "{out}");
        assert!(out.contains("History: All time"), "{out}");
        assert!(out.contains("Attempts: 3"), "{out}");
        assert!(out.contains("AVG:      150 KPM"), "{out}");
        assert!(
            out.contains("PEAK:     220 KPM (fastest 7 presses in a row); best 10 s: 212 KPM"),
            "{out}"
        );
        assert!(out.contains("PEAK:     252 KPM; best 10 s: - KPM"), "{out}");
        let combined = out.lines().rfind(|l| l.starts_with("Combined")).unwrap();
        assert!(
            combined.contains("190") && combined.contains("252"),
            "{out}"
        );
        assert!(out.contains("2 attempt(s) will be saved"), "{out}");
        assert!(!out.to_lowercase().contains("bpm"), "{out}");
    }
}
