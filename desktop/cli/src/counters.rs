use crate::output::{emit, not_ok, refusal, say, Fault};
use anyhow::{bail, Result};
use opad_ipc::{send_request, IpcRequest, IpcResponse, IpcStream};

/// `counters sync`
pub(crate) async fn sync(conn: &mut IpcStream) -> Result<()> {
    say!("Requesting safe counter & clock synchronization...");
    match send_request(conn, &IpcRequest::ForceSync).await? {
        IpcResponse::SyncCompleted {
            success: true,
            counters,
        } => {
            say!("✓ Sync succeeded!");
            say!("  K1: {}", counters.lifetime_key1);
            say!("  K2: {}", counters.lifetime_key2);
            emit(serde_json::json!({ "ok": true, "counters": counters }));
        }
        IpcResponse::OperationRejected { reason } => {
            return Err(refusal(conn, Fault::Rejected, reason).await);
        }
        IpcResponse::Error(e) => return Err(refusal(conn, Fault::Failed, e).await),
        other => bail!("Sync failed: {:?}", other),
    }
    Ok(())
}

/// `counters reset`
pub(crate) async fn reset(conn: &mut IpcStream, yes: bool) -> Result<()> {
    if !yes {
        bail!(
            "Resetting counters is permanent! Pass --yes to confirm: \
             opadctl counters reset --yes"
        );
    }
    let resp = send_request(conn, &IpcRequest::ResetCounters { confirm: yes }).await?;
    match resp {
        IpcResponse::CountersReset { counters } => {
            say!(
                "✓ Counters reset successfully (new generation: {})",
                counters.counter_generation
            );
            emit(serde_json::json!({ "ok": true, "counters": counters }));
        }
        other => return Err(not_ok(conn, other).await),
    }
    Ok(())
}
