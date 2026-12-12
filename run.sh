#!/usr/bin/env bash
# z0-mine — Jalankan mining Z0 QPoW
# Prasyarat: Rust terinstal (https://rustup.rs)
set -euo pipefail
cargo run --release -- "$@"
