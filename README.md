<div align="center">

# Z0-MINE

**Mining manager & wallet tool for Z0 QPoW — Windows & Linux**

Mine Z0 with auto-restart, watchdog, and a built-in wallet generator.  
Everything you need in one repo: the Rust mining manager and the Python wallet tool.

[![Rust](https://img.shields.io/badge/Rust-2021-orange?style=flat-square&logo=rust)](https://www.rust-lang.org/)
[![Python](https://img.shields.io/badge/Python-3.8%2B-blue?style=flat-square&logo=python)](https://www.python.org/)
[![Network](https://img.shields.io/badge/Network-Z0%20QPoW-blueviolet?style=flat-square)](https://github.com/z0-Network/z0)
[![License](https://img.shields.io/badge/License-MIT-yellow?style=flat-square)](LICENSE)
[![Platform](https://img.shields.io/badge/Platform-Windows%20%7C%20Linux-lightgrey?style=flat-square)]()

</div>

---

## Overview

Z0-MINE wraps the official `z0-miner` binary with a production-grade manager:

- **Auto-restart** with exponential backoff and a circuit breaker
- **Watchdog** that detects a frozen miner and restarts it automatically
- **Pool API monitoring** — live worker stats pulled from the official pool
- **Config wizard** — first-run setup with address validation
- **Wallet tool** — create, back up, and manage Z0 wallets without touching private keys in scripts

The repo is split into two independent tools:

| Folder / File | Purpose |
|---|---|
| `src/` + `Cargo.toml` | **z0-mine** — Rust mining manager |
| `wallet/` | **wallet tool** — Python CLI for wallet management |

---

## Repository Structure

```
z0-mine/
├── src/
│   ├── main.rs          # Entry point & CLI routing
│   ├── config.rs        # Config loading, validation, wizard
│   ├── miner.rs         # Process management, watchdog, restart loop
│   ├── setup.rs         # Binary download & verification
│   ├── pool_api.rs      # Pool API polling
│   ├── status.rs        # Status display & instance lock
│   ├── display.rs       # Terminal dashboard rendering
│   └── logger.rs        # Log rotation
├── wallet/
│   └── wallet.py        # Wallet CLI (create, list, address, backup, view-key)
├── Cargo.toml
├── config.toml.example  # Template — copy to config.toml and fill in your address
└── README.md
```

---

## Quick Start — Mining

### Requirements

- Rust 1.75+ (`rustup` recommended)
- Windows x64 **or** Linux x86\_64
- An NVIDIA GPU (CUDA) **or** CPU fallback

### 1. Clone

```bash
git clone https://github.com/dani12po/Z0-mining.git
cd Z0-mining
```

### 2. Create your config

```bash
cp config.toml.example config.toml
```

Edit `config.toml` and set your Z0 payout address:

```toml
address = "z01...your-payout-address"
rig     = "my-rig"
engine  = "auto"   # auto | cuda | wgpu | cpu
```

> Don't have a wallet yet? Create one first — see the **Wallet** section below.

### 3. Build & run

```bash
cargo build --release
cargo run --release
```

The manager downloads `z0-miner` automatically on first run, verifies its SHA-256 checksum, and starts mining.

---

## Mining Manager — Commands

```bash
# Start mining (default command)
cargo run --release

# List detected GPUs / CPUs
cargo run --release -- devices

# Run a quick benchmark (30 s)
cargo run --release -- benchmark --duration 30

# Show mining status from local logs + pool API
cargo run --release -- status

# Update z0-miner binary to the latest release
cargo run --release -- update

# Edit config from the CLI
cargo run --release -- config --address z01...  --rig my-rig  --engine cuda

# Show current config
cargo run --release -- config --show
```

---

## Mining Manager — Configuration

Copy `config.toml.example` to `config.toml` and adjust as needed.

```toml
address = "z01...your-payout-address"
rig     = "my-rig"
engine  = "auto"          # auto | cuda | wgpu | cpu

# devices    = "0"        # GPU index (comma-separated for multi-GPU)
# cpu_workers = 4         # CPU thread count
# gpu_throttle_ms = 50    # Throttle for desktop use

[watchdog]
enabled         = true
timeout_seconds = 300     # Restart if no output for 5 minutes

[restart]
enabled                  = true
initial_backoff_seconds  = 5
max_backoff_seconds      = 300
stable_runtime_seconds   = 600   # Reset backoff after 10 min stable
max_consecutive_failures = 10    # Circuit breaker threshold

[monitoring]
pool_api_enabled      = true
poll_interval_seconds = 30

[logging]
enabled      = true
max_size_mb  = 10
max_files    = 5
```

> `config.toml` is **gitignored** — your payout address never reaches the repository.

---

## Platform Support

| Platform | Mining | Wallet |
|---|---|---|
| Windows x64 | ✅ | ✅ |
| Linux x86\_64 | ✅ | ✅ |
| macOS | ⚠️ Not tested | ⚠️ Not tested |

---

## Quick Start — Wallet

The wallet tool lives in `wallet/wallet.py` and wraps the official `z0-wallet` binary.  
It never captures your 24-word seed phrase — it appears directly in your terminal.

### Requirements

- Python 3.8+
- Windows x64 or Linux x86\_64

### Create a wallet

```bash
cd wallet
python wallet.py create
```

The tool:
1. Downloads and verifies `z0-wallet` + `pa2-prover` binaries (SHA-256 checked)
2. Prompts for a passphrase (or generates one with `--auto-passphrase`)
3. Displays your 24-word seed phrase **once** — write it on paper now
4. Saves `wallet.json`, `backup.json`, and `recovery.key` under `wallet/wallet-1/`
5. Offers to write your address to `config.toml` so the miner is ready immediately

```bash
# Auto-generate a random passphrase (saved to passphrase.txt, permission 0600)
python wallet.py create --auto-passphrase

# Custom wallet name
python wallet.py create --name rig1
```

---

## Wallet — All Commands

```bash
# List all wallets
python wallet.py list

# Get / refresh your payout address
python wallet.py address

# Set an address you already know
python wallet.py address --set z01...

# Create a new backup + recovery key pair
python wallet.py backup

# Export view key (read-only key for auditing)
python wallet.py view-key

# Check wallet integrity
python wallet.py check
```

---

## Wallet — File Structure

```
wallet/
└── wallet-1/
    ├── wallet.json       # Encrypted wallet (z0-wallet format)
    ├── backup.json       # Public backup — safe to store
    ├── recovery.key      # Recovery key — store SEPARATELY from backup
    └── info.json         # Public metadata (address, date) — no secrets
```

> **Security rule:** `backup.json` + `recovery.key` together = full wallet control.  
> Store them in **different locations**.

The entire `wallet/` folder is gitignored. No wallet data ever enters the repository.

---

## Security Notes

| What | Status |
|---|---|
| `config.toml` (payout address) | 🔒 Gitignored |
| `wallet/` (all wallet files) | 🔒 Gitignored |
| `bin/` (downloaded binaries) | 🔒 Gitignored |
| `logs/` (mining logs) | 🔒 Gitignored |
| Binary SHA-256 verification | ✅ Enforced on every download |
| Seed phrase capture in script | ❌ Never — appears only in your terminal |
| Passphrase in script memory | ✅ Written to tempfile 0600, deleted in `finally` |

---

## Troubleshooting

**Miner not starting?**
```bash
cargo run --release -- devices
```
Check that a compatible GPU or CPU is listed. If the binary is missing, re-run to trigger the auto-download.

**"Alamat tidak valid" / address rejected?**
Z0 short addresses are 62–70 characters starting with `z01`.  
Long addresses are ≥ 200 characters. Regenerate with `python wallet.py address`.

**Miner keeps restarting?**
Check `logs/miner.log` for error messages. If you hit the circuit breaker (10 consecutive failures), the manager stops automatically — fix the underlying issue and restart.

**Pool API not updating?**
Set `pool_api_enabled = false` in `config.toml` to disable polling if the pool endpoint is temporarily unavailable.

**Binary checksum mismatch?**
The download was corrupted. Delete the partial file and re-run — the manager downloads it again automatically.

---

## Building from Source

```bash
# Debug build (faster compile, slower runtime)
cargo build

# Release build (optimized — use this for mining)
cargo build --release

# Run tests
cargo test
```

The release binary is at `target/release/z0-mine` (Linux) or `target\release\z0-mine.exe` (Windows).

---

## Changelog

See [CHANGELOG.md](CHANGELOG.md) for version history.

---

<div align="center">

Built for the Z0 Network · [z0-Network/z0](https://github.com/z0-Network/z0) · [z0-Network/z0-Miner](https://github.com/z0-Network/z0-Miner)

</div>
