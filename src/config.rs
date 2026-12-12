use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use std::io::{self, Write};
use std::path::PathBuf;

/// Lokasi config default relatif terhadap direktori kerja
#[allow(dead_code)]
pub const CONFIG_PATH: &str = "config.toml";

/// Versi miner resmi terbaru (diupdate lewat `update`)
pub const MINER_VERSION: &str = "1.0.0";

/// URL GitHub Releases untuk z0-miner
pub const RELEASES_URL: &str = "https://api.github.com/repos/z0-Network/z0-Miner/releases/latest";

/// SHA-256 release v1.0.0 yang terverifikasi dari halaman GitHub Releases
#[allow(dead_code)]
pub const SHA256_WINDOWS: &str = "d2a1a5948bae4e6bfe70f3f1c009a77b854893ceac0151be7595db16f9c84781";
#[allow(dead_code)]
pub const SHA256_LINUX: &str = "af9fc442acb8935dd372831641bd6851b2af92e7ea511e5e26353940740f040f";

/// Nama file biner miner
#[cfg(target_os = "windows")]
pub const MINER_BIN: &str = "bin\\z0-miner.exe";
#[cfg(not(target_os = "windows"))]
pub const MINER_BIN: &str = "bin/z0-miner";

/// URL download arsip miner
#[cfg(target_os = "windows")]
#[allow(dead_code)]
pub const MINER_ARCHIVE_NAME: &str = "z0-miner-1.0.0-windows-x86_64-cuda.zip";
#[cfg(not(target_os = "windows"))]
pub const MINER_ARCHIVE_NAME: &str = "z0-miner-1.0.0-linux-x86_64-cuda.tar.gz";

#[allow(dead_code)]
pub fn miner_download_url() -> String {
    format!(
        "https://github.com/z0-Network/z0-Miner/releases/download/v{}/{}",
        MINER_VERSION, MINER_ARCHIVE_NAME
    )
}

/// Panjang minimum short address z0 (tanpa subaddress tag)
pub const ADDR_SHORT_MIN: usize = 62;
/// Panjang maksimum short address z0 (dengan subaddress tag)
pub const ADDR_SHORT_MAX: usize = 70;
/// Panjang alamat long form (sekitar 2873 karakter) — validasi minimal
pub const ADDR_LONG_MIN: usize = 200;

/// Engine yang didukung z0-miner
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum Engine {
    Auto,
    Cuda,
    Wgpu,
    Cpu,
}

impl std::fmt::Display for Engine {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Engine::Auto => write!(f, "auto"),
            Engine::Cuda => write!(f, "cuda"),
            Engine::Wgpu => write!(f, "wgpu"),
            Engine::Cpu => write!(f, "cpu"),
        }
    }
}

impl std::str::FromStr for Engine {
    type Err = anyhow::Error;
    fn from_str(s: &str) -> Result<Self> {
        match s.to_lowercase().as_str() {
            "auto" => Ok(Engine::Auto),
            "cuda" => Ok(Engine::Cuda),
            "wgpu" => Ok(Engine::Wgpu),
            "cpu" => Ok(Engine::Cpu),
            other => bail!(
                "Engine tidak dikenal: '{}'. Pilih: auto, cuda, wgpu, cpu",
                other
            ),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Config {
    /// Alamat payout z0 (z01...)
    pub address: String,

    /// Nama worker/rig yang tampil di pool
    #[serde(default = "default_rig")]
    pub rig: String,

    /// Engine mining
    #[serde(default = "default_engine")]
    pub engine: Engine,

    /// Nomor GPU yang dipakai (opsional, contoh: "0,1")
    #[serde(default)]
    pub devices: Option<String>,

    /// Jumlah thread CPU (opsional)
    #[serde(default)]
    pub cpu_workers: Option<u32>,

    /// Throttle GPU dalam milidetik (opsional, untuk desktop)
    #[serde(default)]
    pub gpu_throttle_ms: Option<u32>,

    /// Menit tanpa output sebelum watchdog restart miner (legacy, kompatibel config lama)
    #[serde(default = "default_watchdog_minutes")]
    pub watchdog_minutes: u64,

    /// Maksimum detik backoff antara restart (legacy)
    #[serde(default = "default_max_backoff_secs")]
    pub max_backoff_secs: u64,

    #[serde(default)]
    pub watchdog: WatchdogConfig,
    #[serde(default)]
    pub restart: RestartConfig,
    #[serde(default)]
    pub monitoring: MonitoringConfig,
    #[serde(default)]
    pub logging: LoggingConfig,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WatchdogConfig {
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default = "default_watchdog_secs")]
    pub timeout_seconds: u64,
}
impl Default for WatchdogConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            timeout_seconds: default_watchdog_secs(),
        }
    }
}
fn default_watchdog_secs() -> u64 {
    300
}
fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RestartConfig {
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default = "default_initial_backoff")]
    pub initial_backoff_seconds: u64,
    #[serde(default = "default_max_backoff_secs")]
    pub max_backoff_seconds: u64,
    #[serde(default = "default_stable_runtime")]
    pub stable_runtime_seconds: u64,
    #[serde(default = "default_circuit_breaker")]
    pub max_consecutive_failures: u32,
}
impl Default for RestartConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            initial_backoff_seconds: default_initial_backoff(),
            max_backoff_seconds: default_max_backoff_secs(),
            stable_runtime_seconds: default_stable_runtime(),
            max_consecutive_failures: default_circuit_breaker(),
        }
    }
}
fn default_initial_backoff() -> u64 {
    5
}
fn default_stable_runtime() -> u64 {
    600
}
fn default_circuit_breaker() -> u32 {
    10
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MonitoringConfig {
    #[serde(default = "default_true")]
    pub pool_api_enabled: bool,
    #[serde(default = "default_poll_interval")]
    pub poll_interval_seconds: u64,
}
impl Default for MonitoringConfig {
    fn default() -> Self {
        Self {
            pool_api_enabled: true,
            poll_interval_seconds: default_poll_interval(),
        }
    }
}
fn default_poll_interval() -> u64 {
    30
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LoggingConfig {
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default = "default_log_mb")]
    pub max_size_mb: u64,
    #[serde(default = "default_log_files")]
    pub max_files: u32,
}
impl Default for LoggingConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            max_size_mb: default_log_mb(),
            max_files: default_log_files(),
        }
    }
}
fn default_log_mb() -> u64 {
    10
}
fn default_log_files() -> u32 {
    5
}

impl Config {
    /// Timeout watchdog efektif: nilai nested jika eksplisit lebih masuk akal, else legacy menit.
    pub fn watchdog_timeout_secs(&self) -> u64 {
        // Nested default 300 == legacy 5*60; legacy field menang bila diubah user lama.
        let legacy = self.watchdog_minutes.saturating_mul(60);
        if legacy != 300 {
            legacy
        } else {
            self.watchdog.timeout_seconds
        }
    }
    pub fn max_backoff(&self) -> u64 {
        if self.max_backoff_secs != 300 {
            self.max_backoff_secs
        } else {
            self.restart.max_backoff_seconds
        }
    }
    pub fn validate(&self) -> Result<()> {
        validate_address(&self.address)?;
        if self.watchdog.timeout_seconds == 0 {
            bail!("watchdog.timeout_seconds harus > 0");
        }
        if self.restart.max_backoff_seconds == 0 {
            bail!("restart.max_backoff_seconds harus > 0");
        }
        if self.restart.initial_backoff_seconds > self.restart.max_backoff_seconds {
            bail!("initial_backoff > max_backoff");
        }
        if self.monitoring.poll_interval_seconds < 10 {
            bail!("monitoring.poll_interval_seconds minimal 10 (rate limit pool)");
        }
        if self.logging.max_size_mb == 0 || self.logging.max_files == 0 {
            bail!("logging max_size_mb/max_files harus > 0");
        }
        Ok(())
    }
}

fn default_rig() -> String {
    hostname()
}

fn default_engine() -> Engine {
    Engine::Auto
}

fn default_watchdog_minutes() -> u64 {
    5
}

fn default_max_backoff_secs() -> u64 {
    300
}

fn hostname() -> String {
    std::env::var("COMPUTERNAME")
        .or_else(|_| std::env::var("HOSTNAME"))
        .unwrap_or_else(|_| "rig".to_string())
}

/// Validasi alamat z0.
/// Aturan: harus diawali "z01", dan panjangnya 62–70 karakter (short form,
/// subaddress tag menambah beberapa karakter) atau ≥200 karakter (long form).
pub fn validate_address(addr: &str) -> Result<()> {
    if !addr.starts_with("z01") {
        bail!(
            "Alamat harus diawali 'z01', bukan '{}'",
            &addr[..addr.len().min(10)]
        );
    }
    let len = addr.len();
    if (ADDR_SHORT_MIN..=ADDR_SHORT_MAX).contains(&len) {
        // short address valid
        return Ok(());
    }
    if len >= ADDR_LONG_MIN {
        // long address valid
        return Ok(());
    }
    bail!(
        "Panjang alamat tidak valid: {} karakter. \
        Short address: {}–{} karakter, long address: ≥{} karakter.",
        len,
        ADDR_SHORT_MIN,
        ADDR_SHORT_MAX,
        ADDR_LONG_MIN
    );
}

/// Muat config dari file. Kalau tidak ada, jalankan wizard interaktif.
pub fn load_or_create(path: &str) -> Result<Config> {
    let p = PathBuf::from(path);
    if p.exists() {
        let raw = std::fs::read_to_string(&p).with_context(|| format!("Gagal membaca {}", path))?;
        let cfg: Config = toml::from_str(&raw)
            .with_context(|| format!("Format config.toml tidak valid: {}", path))?;
        cfg.validate().with_context(|| "config.toml tidak valid")?;
        Ok(cfg)
    } else {
        wizard(path)
    }
}

/// Wizard interaktif untuk pengaturan pertama kali.
fn wizard(path: &str) -> Result<Config> {
    println!("\n╔══════════════════════════════════════╗");
    println!("║        z0-mine — Setup Pertama       ║");
    println!("╚══════════════════════════════════════╝");
    println!();
    println!("config.toml belum ada. Mari buat sekarang.");
    println!();

    let address = loop {
        print!("Alamat payout z0 (z01...): ");
        io::stdout().flush()?;
        let mut input = String::new();
        io::stdin().read_line(&mut input)?;
        let addr = input.trim().to_string();
        match validate_address(&addr) {
            Ok(()) => break addr,
            Err(e) => println!("  ✗ {}\n", e),
        }
    };

    print!("Nama rig [{}]: ", hostname());
    io::stdout().flush()?;
    let mut rig_input = String::new();
    io::stdin().read_line(&mut rig_input)?;
    let rig = {
        let r = rig_input.trim();
        if r.is_empty() {
            hostname()
        } else {
            r.to_string()
        }
    };

    let cfg = Config {
        address,
        rig,
        engine: Engine::Auto,
        devices: None,
        cpu_workers: None,
        gpu_throttle_ms: None,
        watchdog_minutes: default_watchdog_minutes(),
        max_backoff_secs: default_max_backoff_secs(),
        watchdog: WatchdogConfig::default(),
        restart: RestartConfig::default(),
        monitoring: MonitoringConfig::default(),
        logging: LoggingConfig::default(),
    };

    save(&cfg, path)?;
    println!("\n✓ Config disimpan ke {}\n", path);
    Ok(cfg)
}

/// Simpan config ke file TOML.
pub fn save(cfg: &Config, path: &str) -> Result<()> {
    let raw = toml::to_string_pretty(cfg).context("Gagal serialisasi config")?;
    std::fs::write(path, raw).with_context(|| format!("Gagal menulis {}", path))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn valid_short_address() {
        // 62 karakter (z01 + 59) — batas bawah short form
        let addr = format!("z01{}", "a".repeat(59));
        assert!(validate_address(&addr).is_ok());
    }

    #[test]
    fn valid_short_address_with_subaddress_tag() {
        // 69 karakter (z01 + 66) — short form dengan subaddress tag
        let addr = format!("z01{}", "a".repeat(66));
        assert!(validate_address(&addr).is_ok());
    }

    #[test]
    fn valid_short_address_max() {
        // 70 karakter (z01 + 67) — batas atas short form
        let addr = format!("z01{}", "a".repeat(67));
        assert!(validate_address(&addr).is_ok());
    }

    #[test]
    fn valid_long_address() {
        // panjang form ≥200
        let addr = format!("z01{}", "b".repeat(300));
        assert!(validate_address(&addr).is_ok());
    }

    #[test]
    fn invalid_prefix() {
        let addr = format!("z02{}", "a".repeat(59));
        assert!(validate_address(&addr).is_err());
    }

    #[test]
    fn invalid_length_too_short() {
        // 30 karakter, bukan 62 dan bukan ≥200
        let addr = format!("z01{}", "a".repeat(27));
        assert!(validate_address(&addr).is_err());
    }

    #[test]
    fn engine_roundtrip() {
        use std::str::FromStr;
        for s in &["auto", "cuda", "wgpu", "cpu"] {
            let e = Engine::from_str(s).unwrap();
            assert_eq!(e.to_string(), *s);
        }
    }

    #[test]
    fn engine_unknown() {
        use std::str::FromStr;
        assert!(Engine::from_str("opencl").is_err());
    }

    #[test]
    fn config_toml_roundtrip() {
        let addr = format!("z01{}", "x".repeat(59));
        let cfg = Config {
            address: addr.clone(),
            rig: "test-rig".into(),
            engine: Engine::Cuda,
            devices: Some("0,1".into()),
            cpu_workers: Some(4),
            gpu_throttle_ms: None,
            watchdog_minutes: 5,
            max_backoff_secs: 300,
            watchdog: WatchdogConfig::default(),
            restart: RestartConfig::default(),
            monitoring: MonitoringConfig::default(),
            logging: LoggingConfig::default(),
        };
        let raw = toml::to_string_pretty(&cfg).unwrap();
        let cfg2: Config = toml::from_str(&raw).unwrap();
        assert_eq!(cfg2.address, addr);
        assert_eq!(cfg2.engine, Engine::Cuda);
        assert_eq!(cfg2.devices, Some("0,1".into()));
    }

    #[test]
    fn legacy_config_and_nested_defaults() {
        let addr = format!("z01{}", "x".repeat(59));
        let raw = format!("address=\"{}\"\nrig=\"r1\"\nengine=\"cpu\"\nwatchdog_minutes=7\nmax_backoff_secs=120\n", addr);
        let cfg: Config = toml::from_str(&raw).unwrap();
        assert_eq!(cfg.watchdog_timeout_secs(), 420);
        assert_eq!(cfg.max_backoff(), 120);
        assert!(cfg.restart.enabled && cfg.monitoring.pool_api_enabled);
        assert_eq!(cfg.monitoring.poll_interval_seconds, 30);
        cfg.validate().unwrap();
    }

    #[test]
    fn nested_config_parsed() {
        let addr = format!("z01{}", "x".repeat(59));
        let raw = format!("address=\"{}\"\n[watchdog]\nenabled=true\ntimeout_seconds=900\n[monitoring]\npoll_interval_seconds=60\n", addr);
        let cfg: Config = toml::from_str(&raw).unwrap();
        assert_eq!(cfg.watchdog.timeout_seconds, 900);
        assert_eq!(cfg.monitoring.poll_interval_seconds, 60);
    }
}
