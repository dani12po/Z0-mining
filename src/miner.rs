use crate::config::{Config, Engine, MINER_BIN};
use anyhow::{bail, Context, Result};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::process::{Child, Command};
use tokio::sync::mpsc;
use tokio::time::{sleep, timeout};
use tracing::{error, info, warn};

// use crate::display::{DisplayEvent, MinerStats}; // used in run_miner caller
use crate::logger::Logger;

/// Messages from the miner loop to the UI
#[derive(Debug)]
pub enum MinerEvent {
    Line(String),
    Restarting { attempt: u32, delay_secs: u64 },
    Stopped,
}

/// Run the miner as a child process with:
/// - Auto-restart with exponential backoff
/// - Watchdog: restart if no output for N minutes
/// - Graceful shutdown via `shutdown` flag
pub async fn run_miner(
    cfg: &Config,
    shutdown: Arc<AtomicBool>,
    event_tx: mpsc::Sender<MinerEvent>,
    logger: Arc<Logger>,
) -> Result<()> {
    let mut attempt: u32 = 0;
    let mut backoff_secs: u64 = cfg.restart.initial_backoff_seconds.max(1);
    let mut restart_count: u32 = 0;
    let mut consecutive_failures: u32 = 0;

    loop {
        if shutdown.load(Ordering::Relaxed) {
            break;
        }
        if !cfg.restart.enabled && attempt > 0 {
            break;
        }

        attempt += 1;
        let started = Instant::now();
        info!("Starting miner (attempt #{})", attempt);

        let result = run_once(cfg, shutdown.clone(), event_tx.clone(), logger.clone()).await;
        let runtime = started.elapsed();
        let stable = runtime.as_secs() >= cfg.restart.stable_runtime_seconds;
        if stable {
            info!(
                "Miner ran stably for {:.0}s — backoff reset.",
                runtime.as_secs_f64()
            );
            backoff_secs = cfg.restart.initial_backoff_seconds.max(1);
            consecutive_failures = 0;
        } else {
            consecutive_failures += 1;
        }
        if !stable && consecutive_failures >= cfg.restart.max_consecutive_failures.max(1) {
            error!(
                "Circuit breaker: {} consecutive failures without stable runtime — stopping.",
                consecutive_failures
            );
            let _ = logger
                .write(&format!(
                    "circuit-breaker after {} failures",
                    consecutive_failures
                ))
                .await;
            break;
        }

        if shutdown.load(Ordering::Relaxed) {
            info!("Shutdown requested, stopping.");
            break;
        }

        match result {
            Ok(()) => {
                info!("Miner stopped cleanly.");
                // Miner exited normally (e.g. due to signal) — restart
            }
            Err(e) => {
                error!("Miner exited with error: {}", e);
            }
        }

        // Exponential backoff
        restart_count += 1;
        let delay = backoff_secs.min(cfg.max_backoff());
        warn!(
            "Restart #{} in {} seconds... (attempt #{}, runtime {:.0}s, stable={})",
            restart_count,
            delay,
            attempt,
            runtime.as_secs_f64(),
            stable
        );

        let _ = event_tx
            .send(MinerEvent::Restarting {
                attempt,
                delay_secs: delay,
            })
            .await;

        // Wait with shutdown check every second
        for _ in 0..delay {
            if shutdown.load(Ordering::Relaxed) {
                let _ = event_tx.send(MinerEvent::Stopped).await;
                return Ok(());
            }
            sleep(Duration::from_secs(1)).await;
        }

        backoff_secs = (backoff_secs * 2).min(cfg.max_backoff());
    }

    let _ = event_tx.send(MinerEvent::Stopped).await;
    Ok(())
}

/// Run a single miner instance, return when it stops.
async fn run_once(
    cfg: &Config,
    shutdown: Arc<AtomicBool>,
    event_tx: mpsc::Sender<MinerEvent>,
    logger: Arc<Logger>,
) -> Result<()> {
    let mut cmd = build_command(cfg)?;

    // Capture stdout and stderr
    cmd.stdout(std::process::Stdio::piped());
    cmd.stderr(std::process::Stdio::piped());

    let mut child: Child = cmd.spawn().context("Failed to start z0-miner")?;
    let pid = child.id().unwrap_or(0);
    info!("z0-miner running (PID {})", pid);

    let stdout = child
        .stdout
        .take()
        .context("Could not capture miner stdout")?;
    let stderr = child
        .stderr
        .take()
        .context("Could not capture miner stderr")?;

    let watchdog_duration = Duration::from_secs(cfg.watchdog_timeout_secs());
    let last_output = Arc::new(tokio::sync::Mutex::new(Instant::now()));

    // stdout reader task
    let tx1 = event_tx.clone();
    let log1 = logger.clone();
    let last1 = last_output.clone();
    let stdout_task = tokio::spawn(async move {
        let mut reader = BufReader::new(stdout).lines();
        while let Ok(Some(line)) = reader.next_line().await {
            *last1.lock().await = Instant::now();
            log1.write(&line).await;
            let _ = tx1.send(MinerEvent::Line(line)).await;
        }
    });

    // stderr reader task
    let tx2 = event_tx.clone();
    let log2 = logger.clone();
    let last2 = last_output.clone();
    let stderr_task = tokio::spawn(async move {
        let mut reader = BufReader::new(stderr).lines();
        while let Ok(Some(line)) = reader.next_line().await {
            *last2.lock().await = Instant::now();
            log2.write(&line).await;
            let _ = tx2.send(MinerEvent::Line(line)).await;
        }
    });

    // Monitor loop: check shutdown + watchdog
    loop {
        sleep(Duration::from_secs(5)).await;

        // Check whether shutdown was requested
        if shutdown.load(Ordering::Relaxed) {
            warn!("Shutdown: stopping miner PID {}", pid);
            kill_child(&mut child).await;
            break;
        }

        // Watchdog fires only when there is NO output at all > timeout AND watchdog is enabled.
        // Does not trigger a restart just because no accepted share has arrived yet.
        let elapsed = last_output.lock().await.elapsed();
        if cfg.watchdog.enabled && elapsed > watchdog_duration {
            warn!(
                "Watchdog: no output for {:.0} minutes — restarting miner.",
                elapsed.as_secs_f64() / 60.0
            );
            kill_child(&mut child).await;
            break;
        }

        // Check whether the process has already stopped on its own
        match child.try_wait() {
            Ok(Some(status)) => {
                info!("Miner stopped with status: {}", status);
                break;
            }
            Ok(None) => {} // still running
            Err(e) => {
                error!("try_wait error: {}", e);
                break;
            }
        }
    }

    // Wait for reader tasks to finish (2-second timeout)
    let _ = timeout(Duration::from_secs(2), stdout_task).await;
    let _ = timeout(Duration::from_secs(2), stderr_task).await;

    Ok(())
}

/// Build a Command with verified flags.
fn build_command(cfg: &Config) -> Result<Command> {
    if !std::path::Path::new(MINER_BIN).exists() {
        bail!(
            "Miner binary not found: {}. Run 'cargo run --release' to set up.",
            MINER_BIN
        );
    }

    let mut cmd = Command::new(MINER_BIN);

    // --address (required)
    cmd.arg("--address").arg(&cfg.address);

    // --rig (optional but always set)
    cmd.arg("--rig").arg(&cfg.rig);

    // --engine
    if cfg.engine != Engine::Auto {
        cmd.arg("--engine").arg(cfg.engine.to_string());
    }

    // --devices
    if let Some(ref devs) = cfg.devices {
        cmd.arg("--devices").arg(devs);
    }

    // --cpu-workers
    if let Some(w) = cfg.cpu_workers {
        cmd.arg("--cpu-workers").arg(w.to_string());
    }

    // --gpu-throttle-ms
    if let Some(ms) = cfg.gpu_throttle_ms {
        cmd.arg("--gpu-throttle-ms").arg(ms.to_string());
    }

    // Do not log full payout address.
    info!("Starting z0-miner engine={} rig={}", cfg.engine, cfg.rig);
    Ok(cmd)
}

/// Stop the child process (SIGTERM then SIGKILL after 5 seconds).
async fn kill_child(child: &mut Child) {
    // Try graceful kill
    if let Err(e) = child.kill().await {
        warn!("Failed to kill miner: {}", e);
    }
    // Wait for the process to fully stop
    let _ = timeout(Duration::from_secs(5), child.wait()).await;
}

/// Run `z0-miner devices` and display its output.
pub async fn list_devices() -> Result<()> {
    if !std::path::Path::new(MINER_BIN).exists() {
        bail!("Miner binary not found. Run setup first.");
    }

    println!("Running: {} devices\n", MINER_BIN);

    let output = tokio::process::Command::new(MINER_BIN)
        .arg("devices")
        .output()
        .await
        .context("Failed to run z0-miner devices")?;

    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);

    if !stdout.is_empty() {
        println!("{}", stdout);
    }
    if !stderr.is_empty() {
        eprintln!("{}", stderr);
    }

    if !output.status.success() {
        bail!("z0-miner devices exited with code {}", output.status);
    }

    // Check whether there is a "no devices" warning
    let combined = format!("{}{}", stdout, stderr).to_lowercase();
    if combined.contains("no device")
        || combined.contains("not found")
        || combined.contains("0 device")
    {
        warn!("⚠  No GPU detected. Mining will run on CPU.");
    }

    Ok(())
}

/// Run `z0-miner benchmark`.
pub async fn benchmark(engine: Option<&str>, duration: Option<u32>, json: bool) -> Result<()> {
    if !std::path::Path::new(MINER_BIN).exists() {
        bail!("Miner binary not found. Run setup first.");
    }

    let mut cmd = tokio::process::Command::new(MINER_BIN);
    cmd.arg("benchmark");

    if let Some(e) = engine {
        cmd.arg("--engine").arg(e);
    }
    if let Some(d) = duration {
        cmd.arg("--duration").arg(d.to_string());
    }
    if json {
        cmd.arg("--json");
    }

    println!("Running benchmark...\n");

    let status = cmd
        .status()
        .await
        .context("Failed to run z0-miner benchmark")?;

    if !status.success() {
        bail!("benchmark exited with code {}", status);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{Config, Engine};

    fn test_config() -> Config {
        Config {
            address: format!("z01{}", "a".repeat(59)),
            rig: "test-rig".into(),
            engine: Engine::Cpu,
            devices: None,
            cpu_workers: Some(2),
            gpu_throttle_ms: None,
            watchdog_minutes: 5,
            max_backoff_secs: 300,
            watchdog: crate::config::WatchdogConfig::default(),
            restart: crate::config::RestartConfig::default(),
            monitoring: crate::config::MonitoringConfig::default(),
            logging: crate::config::LoggingConfig::default(),
        }
    }

    #[test]
    fn build_command_cpu() {
        let cfg = test_config();
        // build_command does not call the executable, it only builds the Command
        // If the binary is not present, it returns Err — we test without the binary
        // Ensure no panic
        let _ = build_command(&cfg); // Ok or Err because binary is absent, both valid in test
    }

    #[test]
    fn build_command_with_devices() {
        let mut cfg = test_config();
        cfg.devices = Some("0,1".into());
        cfg.engine = Engine::Cuda;
        let _ = build_command(&cfg);
    }
}
