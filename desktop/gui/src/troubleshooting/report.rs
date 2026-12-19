//! The report: everything the Troubleshooting page knows, in one file to
//! send with a bug report

use super::*;

pub fn generate_diagnostic_bundle(app: &App, diag: &DiagnosticsState) -> String {
    let now = local_rfc3339(jiff::Timestamp::now());
    let info = app.device_info.as_ref();

    let logs: Vec<serde_json::Value> = app
        .logs
        .iter()
        .rev()
        .take(50)
        .rev()
        .map(|l| {
            serde_json::json!({
                "time": local_rfc3339(l.ts),
                "level": format!("{:?}", l.level),
                "source": format!("{:?}", l.source),
                "target": l.target,
                "message": l.message,
            })
        })
        .collect();

    let bundle = serde_json::json!({
        "timestamp": now,
        "opad_version": env!("CARGO_PKG_VERSION"),
        "os": std::env::consts::OS,
        "arch": std::env::consts::ARCH,
        "daemon": {
            "online": app.link.online(),
            "tosu_connected": app.tosu_connected,
            "tosu_offsets_missing": app.tosu_offsets_missing,
            "mode": format!("{:?}", app.mode),
            "counters_source": format!("{:?}", app.counters_source),
            "last_sync_time": app.last_sync_time,
            "last_sync_error": app.last_sync_error,
            "storage_error": app.storage_error,
        },
        "device": {
            "connected": app.device_connected,
            "device_id": info.map(|i| i.device_id.clone()).unwrap_or_default(),
            "board_profile": info.map(|i| i.board_profile.clone()).unwrap_or_default(),
            "firmware_version": info.map(|i| i.firmware_version.clone()).unwrap_or_default(),
            "running_partition": info.and_then(|i| i.running_partition.clone()).or_else(|| {
                app.firmware_offer.as_ref().and_then(|o| o.running_partition.clone())
            }),
        },
        "he_calibration": app.he_calibration,
        "device_config": app.config,
        "board_test": diag.board_test.as_ref().map(|r| match r {
            Ok(report) => serde_json::json!({
                "report": report,
                "checks": board_test::evaluate(report),
            }),
            Err(e) => serde_json::json!({ "error": e }),
        }),
        "config": {
            "key1": app.form.letter(1),
            "key2": app.form.letter(2),
            "key1_gpio": app.form.draft.key1_gpio,
            "key2_gpio": app.form.draft.key2_gpio,
            "debounce_us": app.form.draft.debounce_us,
            "brightness": app.form.draft.brightness,
            "sleep_seconds": app.form.draft.display_sleep_seconds,
            "gameplay_display_hz": app.form.draft.gameplay_display_hz,
            "autostart_tray": app.autostart_tray,
        },
        "counters": {
            "active_k1": app.counters.lifetime_key1,
            "active_k2": app.counters.lifetime_key2,
            "k3": app.key3,
            "game_keys": app.config.game_keys,
            "active_generation": app.counters.counter_generation,
            "pc_k1": app.pc_counters.as_ref().map(|c| c.lifetime_key1),
            "pc_k2": app.pc_counters.as_ref().map(|c| c.lifetime_key2),
            "pc_generation": app.pc_counters.as_ref().map(|c| c.counter_generation),
            "esp_k1": app.esp_counters.as_ref().map(|c| c.lifetime_key1),
            "esp_k2": app.esp_counters.as_ref().map(|c| c.lifetime_key2),
            "esp_generation": app.esp_counters.as_ref().map(|c| c.counter_generation),
        },
        "latency_stats": app.latency.as_ref().map(|l| serde_json::json!({
            "samples": l.samples,
            "p50_us": l.p50_us,
            "p99_us": l.p99_us,
            "p999_us": l.p999_us,
            "max_us": l.max_us,
            "deferred_reports": l.deferred_reports,
        })),
        "input_tester_session": {
            "key1": {
                "press_count": diag.k1.press_count,
                "definite_chatter_count": diag.k1.definite_chatter_count,
                "fast_flutter_count": diag.k1.fast_flutter_count,
                "shortest_repress_ms": diag.k1.shortest_repress_ms,
                "last_hold_ms": diag.k1.last_hold_ms,
            },
            "key2": {
                "press_count": diag.k2.press_count,
                "definite_chatter_count": diag.k2.definite_chatter_count,
                "fast_flutter_count": diag.k2.fast_flutter_count,
                "shortest_repress_ms": diag.k2.shortest_repress_ms,
                "last_hold_ms": diag.k2.last_hold_ms,
            },
            "key3": {
                "press_count": diag.k3.press_count,
                "definite_chatter_count": diag.k3.definite_chatter_count,
                "fast_flutter_count": diag.k3.fast_flutter_count,
                "shortest_repress_ms": diag.k3.shortest_repress_ms,
                "last_hold_ms": diag.k3.last_hold_ms,
            },
            "simultaneous_presses": diag.simultaneous_press_count,
        },
        "recent_logs": logs,
    });

    serde_json::to_string_pretty(&bundle).unwrap_or_else(|e| format!("{{\"error\": \"{}\"}}", e))
}

/// RFC 3339 in the PC's own time zone, as the logs are shown
fn local_rfc3339(t: jiff::Timestamp) -> String {
    t.to_zoned_datetime(jiff::tz::TimeZone::system())
        .strftime("%Y-%m-%dT%H:%M:%S%.f%:z")
        .to_string()
}
