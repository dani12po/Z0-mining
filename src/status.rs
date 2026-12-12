use crate::display::MinerStats;
use crate::logger::Logger;
use anyhow::{bail, Context, Result};
use std::io::Write;
use std::path::Path;
use std::sync::Arc;

/// OS-atomic instance lock via create_new (atomic on Windows & POSIX).
/// Prevents two managers/miners from running simultaneously.
pub struct InstanceLock {
    path: String,
}
impl InstanceLock {
    pub fn acquire(path: &str) -> Result<Self> {
        match std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(path)
        {
            Ok(mut f) => {
                writeln!(f, "{}", std::process::id())?;
                Ok(Self {
                    path: path.to_string(),
                })
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                let pid = std::fs::read_to_string(path).unwrap_or_default();
                bail!("Another z0-mine instance is already running (lock {} pid={}). Stop the old instance or remove the lock if you are sure it is stale.", path, pid.trim())
            }
            Err(e) => Err(e).with_context(|| format!("Failed to create lock {}", path)),
        }
    }
    #[allow(dead_code)]
    pub fn path(&self) -> &str {
        &self.path
    }
}
impl Drop for InstanceLock {
    fn drop(&mut self) {
        if let Ok(pid) = std::fs::read_to_string(&self.path) {
            if pid.trim() == std::process::id().to_string() {
                let _ = std::fs::remove_file(&self.path);
            }
        }
    }
}

#[allow(dead_code)]
pub fn is_miner_running() -> bool {
    Path::new("z0-mine.lock").exists()
}
#[allow(dead_code)]
pub fn create_lock() {
    let _ = InstanceLock::acquire("z0-mine.lock");
}
#[allow(dead_code)]
pub fn remove_lock() {
    let _ = std::fs::remove_file("z0-mine.lock");
}

pub fn lock_info() -> Option<(String, std::time::SystemTime)> {
    let p = Path::new("z0-mine.lock");
    let pid = std::fs::read_to_string(p).ok()?;
    let mtime = p.metadata().ok()?.modified().ok()?;
    Some((pid.trim().to_string(), mtime))
}

#[allow(dead_code)]
pub async fn show_status(logger: Arc<Logger>) -> Result<()> {
    show_status_full(logger, false).await
}

pub async fn show_status_full(logger: Arc<Logger>, json: bool) -> Result<()> {
    let lines = logger.tail(200).await;
    let mut stats = MinerStats::new();
    for l in &lines {
        stats.update(l);
    }
    let mut pool_snap = None;
    if let Some(wid) = stats.worker_id.clone() {
        let client = reqwest::Client::builder()
            .use_rustls_tls()
            .user_agent("z0-mine/0.2.0")
            .timeout(std::time::Duration::from_secs(10))
            .build()
            .ok();
        if let Some(c) = client {
            let api = crate::pool_api::PoolApi::new(c);
            match api.miner(&wid).await {
                Ok(s) => pool_snap = Some(s),
                Err(e) => {
                    if !json {
                        println!("Pool API: unavailable ({})", e);
                    }
                }
            }
        }
    }
    if json {
        println!(
            "{}",
            serde_json::json!({
                "hashrate": stats.hashrate, "hashrate_avg": stats.hashrate_avg, "uptime_seconds": stats.uptime_seconds,
                "shares_sent": stats.shares_sent, "shares_accepted": stats.shares_accepted, "shares_rejected": stats.shares_rejected,
                "quantus_blocks": stats.quantus_blocks, "z0_blocks": stats.z0_blocks,
                "worker_id": stats.worker_id, "network": stats.network, "lane": stats.lane, "engine": stats.engine, "gpu": stats.gpu,
                "pool_connected": stats.pool_connected,
                "pool_api": pool_snap.as_ref().map(|p| serde_json::json!({"immature":p.immature,"payable":p.payable,"in_flight":p.in_flight,"paid":p.paid})),
                "lock": lock_info().map(|(pid,_)| pid),
            })
        );
        return Ok(());
    }
    println!("┌─────────────────────────────────────────┐");
    println!("│           z0-mine Status                │");
    println!("└─────────────────────────────────────────┘\n");
    match lock_info() {
        Some((pid, _)) => println!("Manager instance: RUNNING (pid {})", pid),
        None => println!("Manager instance: STOPPED"),
    }
    println!("\nMiner (from local log):\n  {}", stats.render_summary());
    if let Some(w) = &stats.worker_id {
        println!("  Worker: {}", w);
    }
    if let Some(p) = &pool_snap {
        println!(
            "\nPool API:\n  Immature: {}\n  Payable : {}\n  In flight: {}\n  Paid    : {}",
            p.immature.as_deref().unwrap_or("-"),
            p.payable.as_deref().unwrap_or("-"),
            p.in_flight.as_deref().unwrap_or("-"),
            p.paid.as_deref().unwrap_or("-")
        );
    }
    println!("\n── Recent log ────────────────────");
    if lines.is_empty() {
        println!("  (no log entries yet)");
    } else {
        for l in lines
            .iter()
            .rev()
            .take(50)
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
        {
            println!("  {}", l);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn lock_lifecycle_and_duplicate() {
        let p = std::env::temp_dir().join(format!("z0mine-test-{}.lock", std::process::id()));
        let ps = p.to_str().unwrap();
        let _ = std::fs::remove_file(ps);
        {
            let _l = InstanceLock::acquire(ps).unwrap();
            assert!(InstanceLock::acquire(ps).is_err());
        }
        assert!(!p.exists());
    }
}
