# TEST REPORT — Z0-MINE v0.2.0 (2026-12-12)

| Perintah | Hasil |
|----------|-------|
| `cargo fmt --check` | LULUS |
| `cargo test --locked` | **29 passed, 0 failed** |
| `cargo build --release --locked` | LULUS |
| `python -m unittest test_wallet.py` | **63 tests OK (skipped=1)** |
| `cargo clippy --all-targets --all-features -- -D warnings` | TIDAK DIJALANKAN — komponen clippy tidak terpasang pada toolchain `nightly-2026-09-01-x86_64-pc-windows-gnu` (`rustup component add clippy` diperlukan) |

## Cakupan tests baru

- **Parser** (`src/display.rs`): fixture persis `logs/miner.log`
  (`288.19 KH/s (avg 259.48 KH/s, up 4463s) | shares sent 602 ok 602 bad 0 | quantus blocks 0 | z0 blocks 0`)
  — counter kumulatif tidak terakumulasi ganda saat baris diulang; unit H/KH/MH/GH;
  baris registrasi (network/pool/lane/worker/payout); baris engine wgpu Intel Vulkan;
  `connecting to pool … as z0w…`; bad/blocks.
- **Pool API** (`src/pool_api.rs`): fixture JSON toleran field tambahan & field hilang.
  Live API: UNVERIFIED (403 dari lingkungan audit, lihat AUDIT_REPORT.md).
- **Download** (`src/setup.rs`): SHA-256 fixture, parser `SHA256SUMS`, parser digest
  `sha256:…`, pemilihan nama asset per platform. Tidak ada mock-server HTTP di suite ini.
- **Process** (`src/status.rs`): instance lock ganda ditolak, cleanup saat drop.
- **Config** (`src/config.rs`): config legacy flat & nested baru, default aman.
- **Logger**: write/tail & pembuatan direktori (existing).

Tidak ada mining sungguhan yang dijalankan oleh test suite.
