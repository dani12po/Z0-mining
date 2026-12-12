@echo off
REM z0-mine — Jalankan mining Z0 QPoW
REM Prasyarat: Rust terinstal (https://rustup.rs)
cargo run --release -- %*
