use crate::args::LogsArgs;
use crate::output::json_mode;
use anyhow::Result;
use opad_ipc::{send_request, IpcRequest, IpcResponse, IpcStream};
use std::time::Duration;

/// `logs`
pub(crate) async fn logs(
    conn: &mut IpcStream,
    LogsArgs {
        limit,
        follow,
        level,
        source,
    }: LogsArgs,
) -> Result<()> {
    let mut since_seq = None;
    let mut first_batch = true;

    loop {
        // The daemon filters before applying `limit`; the filter is
        // repeated here for an older daemon that ignores it
        let resp = send_request(
            conn,
            &IpcRequest::GetLogEntries {
                since_seq,
                limit,
                level,
                source,
            },
        )
        .await?;
        if let IpcResponse::LogEntries { entries, .. } = resp {
            // From the last entry received, never the daemon's latest:
            // a burst over `limit` leaves the rest for the next poll
            since_seq = next_since_seq(since_seq, &entries);
            let shown: Vec<_> = entries
                .iter()
                .filter(|e| level.is_none_or(|l| e.level >= l))
                .filter(|e| source.is_none_or(|s| e.source == s))
                .collect();
            if first_batch && !follow && !json_mode() {
                println!("=== OPad Monitor (Last {} entries) ===", shown.len());
            }
            for entry in shown {
                if json_mode() {
                    // One entry a line, so a follow can be read as it comes
                    println!("{}", serde_json::to_string(entry)?);
                } else {
                    println!("{}", entry.format_line());
                }
            }
        }
        first_batch = false;

        if !follow {
            break;
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
    Ok(())
}

/// The `monitor` cursor after a reply: the last entry received. The daemon
/// returns the first `limit` entries after it, so jumping to its latest seq
/// would drop the rest of a burst; with nothing received it stays put.
fn next_since_seq(since_seq: Option<u64>, entries: &[opad_model::LogEntry]) -> Option<u64> {
    entries.last().map(|e| e.seq).or(since_seq)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_monitor_cursor_follows_the_last_entry_received() {
        use opad_model::{LogEntry, LogLevel, LogSource};
        let entry = |seq| LogEntry::new(seq, LogSource::Host, LogLevel::Info, "t", "m");
        // A burst over `limit`: 51.. must still be fetched next time
        let burst: Vec<_> = (1..=50).map(entry).collect();
        assert_eq!(next_since_seq(None, &burst), Some(50));
        assert_eq!(next_since_seq(Some(50), &[]), Some(50));
        assert_eq!(next_since_seq(None, &[]), None);
        // A single entry is not fetched again
        assert_eq!(next_since_seq(None, &[entry(1)]), Some(1));
    }
}
