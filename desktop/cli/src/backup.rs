use crate::args::{ExportArgs, ImportArgs};
use crate::output::{confirm, emit, not_ok, rejected, say};
use anyhow::{bail, Context, Result};
use opad_ipc::{send_request, IpcRequest, IpcResponse, IpcStream};
use opad_model::JsonBackup;

/// `backup export`
pub(crate) async fn export(conn: &mut IpcStream, ExportArgs { file }: ExportArgs) -> Result<()> {
    let resp = send_request(conn, &IpcRequest::ExportBackup).await?;
    if let IpcResponse::BackupExported(backup) = resp {
        let json_data = serde_json::to_string_pretty(&backup)?;
        std::fs::write(&file, json_data)
            .with_context(|| format!("Failed to write to file {}", file.display()))?;
        say!("✓ Backup exported to {}", file.display());
        emit(serde_json::json!({ "ok": true, "file": file }));
    } else {
        return Err(not_ok(conn, resp).await);
    }
    Ok(())
}

/// `backup import`
pub(crate) async fn import(
    conn: &mut IpcStream,
    ImportArgs { file, yes }: ImportArgs,
) -> Result<()> {
    let text = std::fs::read_to_string(&file)
        .with_context(|| format!("Failed to read file {}", file.display()))?;
    let backup: JsonBackup =
        serde_json::from_str(&text).context("Failed to parse JSON backup file")?;

    backup
        .validate()
        .map_err(|e| anyhow::anyhow!("Validation error: {}", e))?;

    // Preview via IPC (§P1-5)
    let preview_resp = send_request(conn, &IpcRequest::PreviewImport(backup.clone())).await?;
    match preview_resp {
        IpcResponse::ImportPreview {
            current,
            incoming,
            device_id_matches,
            is_counter_rollback,
            warnings,
        } => {
            say!("=== Import Preview ===");
            if let Some(cur) = current {
                say!("Current:  Device ID: {}", cur.device_id);
                say!(
                    "          Key 1: {} ({} presses)",
                    cur.config.key1_char(),
                    cur.lifetime_key1
                );
                say!(
                    "          Key 2: {} ({} presses)",
                    cur.config.key2_char(),
                    cur.lifetime_key2
                );
                if let Some(k3) = cur.lifetime_key3 {
                    say!(
                        "          Key 3: {} ({} presses)",
                        cur.config.key3_char(),
                        k3
                    );
                    say!(
                        "          Game keys: {}",
                        opad_model::game_keys_names(cur.config.game_keys)
                    );
                }
            }
            say!("Incoming: Device ID: {}", incoming.device.device_id);
            say!(
                "          Key 1: {} ({} presses)",
                incoming.config.key1,
                incoming.stats.lifetime_key1
            );
            say!(
                "          Key 2: {} ({} presses)",
                incoming.config.key2,
                incoming.stats.lifetime_key2
            );
            if let Some(k3) = &incoming.config.key3 {
                match incoming.stats.lifetime_key3 {
                    Some(n) => say!("          Key 3: {} ({} presses)", k3, n),
                    None => say!("          Key 3: {} (count kept)", k3),
                }
            }
            if let Some(game) = incoming.config.game_keys {
                say!("          Game keys: {}", opad_model::game_keys_names(game));
            }

            if !device_id_matches {
                say!("\n  ⚠ Note: Backup device ID does not match current pad.");
            }
            if is_counter_rollback {
                say!("  ⚠ Warning: Counter rollback detected.");
            }
            if !warnings.is_empty() {
                say!("\nWarnings:");
                for w in &warnings {
                    say!("  ⚠ {}", w);
                }
            }

            if !yes && !confirm(
                "\nProceed with import? [y/N]: ",
                "Confirmation required to import backup. Run with --yes in non-interactive mode.",
            )? {
                say!("Import cancelled.");
                emit(serde_json::json!({ "ok": true, "imported": false }));
                return Ok(());
            }

            let resp = send_request(
                conn,
                &IpcRequest::ImportBackup {
                    backup,
                    confirm: true,
                },
            )
            .await?;
            match resp {
                IpcResponse::BackupImported {
                    success: true,
                    counters,
                    ..
                } => {
                    say!(
                        "✓ Backup imported and synchronized successfully (generation: {})!",
                        counters.counter_generation
                    );
                    emit(serde_json::json!({ "ok": true, "counters": counters }));
                }
                IpcResponse::OperationRejected { reason } => {
                    return Err(rejected(reason));
                }
                IpcResponse::Error(e) => bail!("{}", e),
                other => bail!("Unexpected response from daemon: {:?}", other),
            }
        }
        IpcResponse::OperationRejected { reason } => {
            return Err(rejected(format!("Preview rejected: {reason}")));
        }
        IpcResponse::Error(e) => bail!("Preview error: {}", e),
        other => {
            bail!("Unexpected preview response: {:?}", other);
        }
    }
    Ok(())
}
