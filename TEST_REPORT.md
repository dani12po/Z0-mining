# TEST REPORT — Z0-MINE v0.2.0 (2026-12-12)

| Command | Result |
|---------|--------|
| `cargo fmt --check` | PASSED |
| `cargo test --locked` | **29 passed, 0 failed** |
| `cargo build --release --locked` | PASSED |
| `python -m unittest test_wallet.py` | **63 tests OK (skipped=1)** |
| `cargo clippy --all-targets --all-features -- -D warnings` | NOT RUN — clippy component not installed on toolchain `nightly-2026-09-01-x86_64-pc-windows-gnu` (`rustup component add clippy` required) |

## New test coverage

- **Parser** (`src/display.rs`): exact fixture from `logs/miner.log`
  (`288.19 KH/s (avg 259.48 KH/s, up 4463s) | shares sent 602 ok 602 bad 0 | quantus blocks 0 | z0 blocks 0`)
  — cumulative counters do not double-accumulate when a line is repeated; units H/KH/MH/GH;
  registration lines (network/pool/lane/worker/payout); wgpu Intel Vulkan engine line;
  `connecting to pool … as z0w…`; bad/blocks.
- **Pool API** (`src/pool_api.rs`): tolerant JSON fixture for extra and missing fields.
  Live API: UNVERIFIED (403 from audit environment, see AUDIT_REPORT.md).
- **Download** (`src/setup.rs`): SHA-256 fixture, `SHA256SUMS` parser, `sha256:…` digest
  parser, per-platform asset name selection. No HTTP mock server in this suite.
- **Process** (`src/status.rs`): duplicate instance lock rejected, cleanup on drop.
- **Config** (`src/config.rs`): legacy flat config and new nested config, safe defaults.
- **Logger**: write/tail & directory creation (existing).

No real mining is performed by the test suite.
