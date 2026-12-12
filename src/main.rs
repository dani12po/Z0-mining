mod config;
mod display;
mod logger;
mod miner;
mod pool_api;
mod setup;
mod status;

use anyhow::{Context, Result};
use clap::{Parser, Subcommand};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use tokio::sync::mpsc;
use tracing::error;
use tracing_subscriber::EnvFilter;

use crate::display::MinerStats;
use crate::logger::Logger;
use crate::miner::MinerEvent;

#[derive(Parser)]
#[command(
    name = "z0-mine",
    version = "0.2.0",
    about = "Z0 QPoW mining manager via the official z0-Network pool",
    long_about = None
)]
struct Cli {
    #[command(subcommand)]
    command: Option<Commands>,

    /// Path to the config file (default: config.toml)
    #[arg(long, default_value = "config.toml", global = true)]
    config: String,
}

#[derive(Subcommand)]
enum Commands {
    /// List available GPU/CPU devices
    Devices,

    /// Run a benchmark without a pool
    Benchmark {
        /// Engine: auto, cuda, wgpu, cpu
        #[arg(long)]
        engine: Option<String>,
        /// Benchmark duration in seconds
        #[arg(long, default_value_t = 30)]
        duration: u32,
        /// JSON output
        #[arg(long)]
        json: bool,
    },

    /// Show mining status (from local log + Pool API)
    Status {
        /// JSON output
        #[arg(long)]
        json: bool,
    },

    /// Update z0-miner to the latest version
    Update,

    /// Edit or display config
    Config {
        /// Show the current config
        #[arg(long)]
        show: bool,
        /// Set the payout address
        #[arg(long)]
        address: Option<String>,
        /// Set the rig name
        #[arg(long)]
        rig: Option<String>,
        /// Set the engine: auto, cuda, wgpu, cpu
        #[arg(long)]
        engine: Option<String>,
        /// Set the number of CPU threads
        #[arg(long)]
        cpu_workers: Option<u32>,
        /// Set GPU numbers, e.g. 0,1
        #[arg(long)]
        devices: Option<String>,
    },
}

#[tokio::main]
async fn main() -> Result<()> {
    // Set up logging to stderr (level from env RUST_LOG, default info)
    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_env("RUST_LOG").unwrap_or_else(|_| EnvFilter::new("info")),
        )
        .with_target(false)
        .with_writer(std::io::stderr)
        .init();

    let cli = Cli::parse();

    match cli.command {
        // ── devices ────────────────────────────────────────────
        Some(Commands::Devices) => {
            setup_miner_if_needed().await?;
            miner::list_devices().await?;
        }

        // ── benchmark ──────────────────────────────────────────
        Some(Commands::Benchmark {
            engine,
            duration,
            json,
        }) => {
            setup_miner_if_needed().await?;
            miner::benchmark(engine.as_deref(), Some(duration), json).await?;
        }

        // ── status ─────────────────────────────────────────────
        Some(Commands::Status { json }) => {
            let logger = Arc::new(Logger::new("logs/miner.log"));
            logger.init().await?;
            status::show_status_full(logger, json).await?;
        }

        // ── update ─────────────────────────────────────────────
        Some(Commands::Update) => {
            let client = build_http_client()?;
            setup::update(&client).await?;
        }

        // ── config ─────────────────────────────────────────────
        Some(Commands::Config {
            show,
            address,
            rig,
            engine,
            cpu_workers,
            devices,
        }) => {
            handle_config_cmd(
                &cli.config,
                show,
                address,
                rig,
                engine,
                cpu_workers,
                devices,
            )
            .await?;
        }

        // ── default: start mining ───────────────────────────────
        None => {
            run_mining(&cli.config).await?;
        }
    }

    Ok(())
}

/// Ensure the miner binary is available, downloading it if necessary.
async fn setup_miner_if_needed() -> Result<()> {
    let client = build_http_client()?;
    setup::ensure_miner(&client).await?;
    Ok(())
}

/// Main mining loop.
async fn run_mining(config_path: &str) -> Result<()> {
    // 1. Load or create config
    let cfg = config::load_or_create(config_path)?;
    println!(
        "Payout address : {}",
        &cfg.address[..cfg.address.len().min(20)]
    );
    println!("Rig            : {}", cfg.rig);
    println!("Engine         : {}", cfg.engine);
    println!();

    // 2. Set up miner binary
    let client = build_http_client()?;
    setup::ensure_miner(&client).await?;

    // 3. Check devices
    println!("Checking devices...");
    if let Err(e) = miner::list_devices().await {
        println!("⚠  Warning: z0-miner devices failed: {}", e);
        println!("   Mining may still run on CPU.");
    }
    println!();

    // 4. Check pool connection
    setup::check_pool_connection().await?;

    // 5. Init logger
    let logger = Arc::new(if cfg.logging.enabled {
        Logger::with_limits(
            "logs/miner.log",
            cfg.logging.max_size_mb,
            cfg.logging.max_files,
        )
    } else {
        Logger::new("logs/miner.log")
    });
    logger.init().await?;
    if !cfg.logging.enabled {
        println!("⚠ Logging disabled in config; miner output still goes to terminal.");
    }

    // 6. Set up graceful shutdown
    let shutdown = Arc::new(AtomicBool::new(false));
    let shutdown_clone = shutdown.clone();

    ctrlc::set_handler(move || {
        println!("\nCtrl+C received. Stopping miner...");
        shutdown_clone.store(true, Ordering::Relaxed);
    })
    .context("Failed to install Ctrl+C handler")?;

    // 7. Instance lock (prevent duplicate manager/miner)
    let _instance_lock = status::InstanceLock::acquire("z0-mine.lock")?;

    // 8. Start the miner loop
    let (event_tx, mut event_rx) = mpsc::channel::<MinerEvent>(256);
    let cfg_clone = cfg.clone();
    let shutdown_clone = shutdown.clone();
    let logger_clone = logger.clone();

    let miner_task = tokio::spawn(async move {
        miner::run_miner(&cfg_clone, shutdown_clone, event_tx, logger_clone).await
    });

    // Pool API polling (read-only, conservative interval)
    let worker_shared = Arc::new(tokio::sync::Mutex::new(None::<String>));
    let pool_snapshot = Arc::new(tokio::sync::Mutex::new(None::<pool_api::MinerSnapshot>));
    let pool_task = if cfg.monitoring.pool_api_enabled {
        let api = Arc::new(pool_api::PoolApi::new(client.clone()));
        let sd = shutdown.clone();
        let w = worker_shared.clone();
        let s = pool_snapshot.clone();
        let interval = cfg.monitoring.poll_interval_seconds;
        Some(tokio::spawn(async move {
            pool_api::poll_loop(api, w, s, sd, interval).await;
        }))
    } else {
        None
    };

    // 9. Display loop — read events and update stats
    let mut stats = MinerStats::new();
    println!("{}", stats.render_header());
    println!();

    let mut header_shown = false;

    while let Some(event) = event_rx.recv().await {
        match event {
            MinerEvent::Line(line) => {
                stats.update(&line);
                if let Some(w) = stats.worker_id.clone() {
                    *worker_shared.lock().await = Some(w);
                }

                // Print miner line as-is
                println!("{}", line);

                // Print summary every N lines (simple approach)
                // Show header once after the pool is detected
                if !header_shown && stats.pool_info.is_some() {
                    println!();
                    println!("{}", stats.render_header());
                    println!();
                    header_shown = true;
                }
            }

            MinerEvent::Restarting {
                attempt,
                delay_secs,
            } => {
                println!(
                    "\n⟳  Miner restart #{} in {} seconds...",
                    attempt, delay_secs
                );
            }

            MinerEvent::Stopped => {
                println!("\n■  Miner stopped.");
                break;
            }
        }
    }

    // 10. Wait for the miner task to finish
    if let Err(e) = miner_task.await {
        error!("Miner task error: {}", e);
    }

    if let Some(t) = pool_task {
        t.abort();
    }

    println!("\nSession summary:\n  {}", stats.render_summary());
    {
        let snap = pool_snapshot.lock().await.clone();
        println!("\n{}", stats.render_dashboard(None, 0, snap.as_ref()));
    }
    // InstanceLock Drop cleans up z0-mine.lock
    println!();

    Ok(())
}

/// Handle the `config` subcommand.
async fn handle_config_cmd(
    config_path: &str,
    show: bool,
    address: Option<String>,
    rig: Option<String>,
    engine: Option<String>,
    cpu_workers: Option<u32>,
    devices: Option<String>,
) -> Result<()> {
    // Load existing config or create via wizard
    let mut cfg = config::load_or_create(config_path)?;

    if show {
        println!("{}", toml::to_string_pretty(&cfg)?);
        return Ok(());
    }

    // Apply changes
    let mut changed = false;

    if let Some(addr) = address {
        config::validate_address(&addr)?;
        cfg.address = addr;
        changed = true;
    }
    if let Some(r) = rig {
        cfg.rig = r;
        changed = true;
    }
    if let Some(e) = engine {
        use std::str::FromStr;
        cfg.engine = config::Engine::from_str(&e)?;
        changed = true;
    }
    if let Some(w) = cpu_workers {
        cfg.cpu_workers = Some(w);
        changed = true;
    }
    if let Some(d) = devices {
        cfg.devices = Some(d);
        changed = true;
    }

    if changed {
        config::save(&cfg, config_path)?;
        println!("✓ Config updated and saved to {}", config_path);
    } else {
        println!("No changes. Use --show to view the current config.");
    }

    Ok(())
}

/// Build an HTTP client with rustls (no openssl).
fn build_http_client() -> Result<reqwest::Client> {
    reqwest::Client::builder()
        .use_rustls_tls()
        .user_agent("z0-mine/0.1.0")
        .build()
        .context("Failed to build HTTP client")
}
