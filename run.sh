#!/usr/bin/env bash
# z0-mine — Run Z0 QPoW mining
# Prerequisite: Rust installed (https://rustup.rs)
set -euo pipefail
cargo run --release -- "$@"
