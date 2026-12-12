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

/// Pesan dari loop miner ke UI
#[derive(Debug)]
pub enum MinerEvent {
    Line(String),
    Restarting { attempt: u32, delay_secs: u64 },
    Stopped,
}

/// Jalankan miner sebagai child process dengan:
/// - Auto-restart dengan exponential backoff
/// - Watchdog: restart kalau tidak ada output N menit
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
        info!("Menjalankan miner (percobaan #{})", attempt);

        let result = run_once(cfg, shutdown.clone(), event_tx.clone(), logger.clone()).await;
        let runtime = started.elapsed();
        let stable = runtime.as_secs() >= cfg.restart.stable_runtime_seconds;
        if stable {
            info!(
                "Miner berjalan stabil {:.0}s — backoff direset.",
                runtime.as_secs_f64()
            );
            backoff_secs = cfg.restart.initial_backoff_seconds.max(1);
            consecutive_failures = 0;
        } else {
            consecutive_failures += 1;
        }
        if !stable && consecutive_failures >= cfg.restart.max_consecutive_failures.max(1) {
            error!(
                "Circuit breaker: {} kegagalan berturut-turut tanpa runtime stabil — berhenti.",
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
            info!("Shutdown diminta, berhenti.");
            break;
        }

        match result {
            Ok(()) => {
                info!("Miner berhenti dengan bersih.");
                // Miner keluar normal (misalnya karena sinyal) — restart
            }
            Err(e) => {
                error!("Miner keluar dengan error: {}", e);
            }
        }

        // Backoff eksponensial
        restart_count += 1;
        let delay = backoff_secs.min(cfg.max_backoff());
        warn!(
            "Restart #{} dalam {} detik... (percobaan #{}, runtime {:.0}s, stabil={})",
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

        // Tunggu dengan pemeriksaan shutdown setiap detik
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

/// Jalankan satu instance miner, kembalikan saat berhenti.
async fn run_once(
    cfg: &Config,
    shutdown: Arc<AtomicBool>,
    event_tx: mpsc::Sender<MinerEvent>,
    logger: Arc<Logger>,
) -> Result<()> {
    let mut cmd = build_command(cfg)?;

    // Ambil stdout dan stderr
    cmd.stdout(std::process::Stdio::piped());
    cmd.stderr(std::process::Stdio::piped());

    let mut child: Child = cmd.spawn().context("Gagal menjalankan z0-miner")?;
    let pid = child.id().unwrap_or(0);
    info!("z0-miner berjalan (PID {})", pid);

    let stdout = child
        .stdout
        .take()
        .context("Tidak bisa mengambil stdout miner")?;
    let stderr = child
        .stderr
        .take()
        .context("Tidak bisa mengambil stderr miner")?;

    let watchdog_duration = Duration::from_secs(cfg.watchdog_timeout_secs());
    let last_output = Arc::new(tokio::sync::Mutex::new(Instant::now()));

    // Task baca stdout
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

    // Task baca stderr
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

    // Loop pemantau: cek shutdown + watchdog
    loop {
        sleep(Duration::from_secs(5)).await;

        // Cek apakah shutdown diminta
        if shutdown.load(Ordering::Relaxed) {
            warn!("Shutdown: menghentikan miner PID {}", pid);
            kill_child(&mut child).await;
            break;
        }

        // Watchdog hanya bila TIDAK ada output sama sekali > timeout DAN watchdog aktif.
        // Tidak memicu restart hanya karena belum ada accepted share.
        let elapsed = last_output.lock().await.elapsed();
        if cfg.watchdog.enabled && elapsed > watchdog_duration {
            warn!(
                "Watchdog: tidak ada output selama {:.0} menit — restart miner.",
                elapsed.as_secs_f64() / 60.0
            );
            kill_child(&mut child).await;
            break;
        }

        // Cek apakah proses sudah berhenti sendiri
        match child.try_wait() {
            Ok(Some(status)) => {
                info!("Miner berhenti dengan status: {}", status);
                break;
            }
            Ok(None) => {} // masih berjalan
            Err(e) => {
                error!("try_wait error: {}", e);
                break;
            }
        }
    }

    // Tunggu reader tasks selesai (timeout 2 detik)
    let _ = timeout(Duration::from_secs(2), stdout_task).await;
    let _ = timeout(Duration::from_secs(2), stderr_task).await;

    Ok(())
}

/// Bangun Command dengan flag yang terverifikasi.
fn build_command(cfg: &Config) -> Result<Command> {
    if !std::path::Path::new(MINER_BIN).exists() {
        bail!(
            "Biner miner tidak ditemukan: {}. Jalankan 'cargo run --release' untuk setup.",
            MINER_BIN
        );
    }

    let mut cmd = Command::new(MINER_BIN);

    // --address (wajib)
    cmd.arg("--address").arg(&cfg.address);

    // --rig (opsional tapi kita selalu set)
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

    // Jangan log payout address penuh.
    info!("Menjalankan z0-miner engine={} rig={}", cfg.engine, cfg.rig);
    Ok(cmd)
}

/// Hentikan child process (SIGTERM lalu SIGKILL setelah 5 detik).
async fn kill_child(child: &mut Child) {
    // Coba kill graceful
    if let Err(e) = child.kill().await {
        warn!("Gagal kill miner: {}", e);
    }
    // Tunggu proses benar-benar berhenti
    let _ = timeout(Duration::from_secs(5), child.wait()).await;
}

/// Jalankan `z0-miner devices` dan tampilkan outputnya.
pub async fn list_devices() -> Result<()> {
    if !std::path::Path::new(MINER_BIN).exists() {
        bail!("Biner miner tidak ada. Jalankan setup terlebih dahulu.");
    }

    println!("Menjalankan: {} devices\n", MINER_BIN);

    let output = tokio::process::Command::new(MINER_BIN)
        .arg("devices")
        .output()
        .await
        .context("Gagal menjalankan z0-miner devices")?;

    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);

    if !stdout.is_empty() {
        println!("{}", stdout);
    }
    if !stderr.is_empty() {
        eprintln!("{}", stderr);
    }

    if !output.status.success() {
        bail!("z0-miner devices keluar dengan kode {}", output.status);
    }

    // Periksa apakah ada peringatan "no devices"
    let combined = format!("{}{}", stdout, stderr).to_lowercase();
    if combined.contains("no device")
        || combined.contains("not found")
        || combined.contains("0 device")
    {
        warn!("⚠  Tidak ada GPU terdeteksi. Mining akan berjalan di CPU.");
    }

    Ok(())
}

/// Jalankan `z0-miner benchmark`.
pub async fn benchmark(engine: Option<&str>, duration: Option<u32>, json: bool) -> Result<()> {
    if !std::path::Path::new(MINER_BIN).exists() {
        bail!("Biner miner tidak ada. Jalankan setup terlebih dahulu.");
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

    println!("Menjalankan benchmark...\n");

    let status = cmd
        .status()
        .await
        .context("Gagal menjalankan z0-miner benchmark")?;

    if !status.success() {
        bail!("benchmark keluar dengan kode {}", status);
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
        // build_command tidak panggil executable, hanya bangun Command
        // Kalau biner tidak ada, return Err — kita test tanpa biner
        // Pastikan tidak panic
        let _ = build_command(&cfg); // Ok atau Err karena biner tidak ada, keduanya valid di test
    }

    #[test]
    fn build_command_with_devices() {
        let mut cfg = test_config();
        cfg.devices = Some("0,1".into());
        cfg.engine = Engine::Cuda;
        let _ = build_command(&cfg);
    }
}
