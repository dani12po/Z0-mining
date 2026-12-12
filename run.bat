@echo off
REM z0-mine — Run Z0 QPoW mining
REM Prerequisite: Rust installed (https://rustup.rs)
cargo run --release -- %*
