# AUDIT REPORT — Z0-MINE v0.2.0 (2026-12-12)

Official sources verified: GitHub Releases API z0-Network/z0-Miner v1.0.0
(windows `.zip` asset sha256 `d2a1a594…84781`, linux `.tar.gz` sha256
`af9fc442…040f0`, `SHA256SUMS` asset present) and real fixture `logs/miner.log`.

## Findings & fixes

| # | Finding | Status |
|---|---------|--------|
| 1 | Parser only recognised `kH/s`, not `KH/s`; searched for `accepted` while the miner uses `ok/bad`; cumulative counters summed per line | FIXED — `src/display.rs` parses the native format, stores the last value, real-fixture tests |
| 2 | Worker ID (`z0w….RIG`), pool, lane, payout, engine/GPU/backend, network, blocks incomplete | FIXED — all parsed from registration/engine/connecting lines |
| 3 | No Pool API integration | FIXED (partial live) — `src/pool_api.rs` read-only, polling ≥30 s, respects 429/Retry-After. **UNVERIFIED live:** `pool.z0.network/api/*` returned 403 from audit environment; parser tolerates extra fields, failures reported as-is |
| 4 | Updater deleted the old binary before verification; new-version checksum could be skipped via interactive prompt; asset version hardcoded | FIXED — `src/setup.rs`: GitHub Releases API, asset digest / `SHA256SUMS`, download to tempdir (512 MB limit), verify before extraction, staged + atomic replace + rollback, `bin/install.json` metadata, platforms without an official release explicitly rejected (macOS etc.) |
| 5 | Existing binary only checked for presence | FIXED — hash verified against metadata; without metadata a baseline of `verified=false` is recorded (provenance UNVERIFIED) |
| 6 | Restart: backoff without stable reset, no circuit breaker, reason/exit code missing | FIXED — `src/miner.rs`: reset after `stable_runtime_seconds`, `max_consecutive_failures` circuit breaker, restart counter |
| 7 | Watchdog only on output timeout | IMPROVED — can be disabled/configured; does not restart just because no share has been seen; still based on absence-of-output > timeout (official miner outputs every ±10 s) |
| 8 | Plain lock file did not prevent duplicates; cleanup race | FIXED — atomic `InstanceLock` `create_new` + Drop cleanup when pid matches (`src/status.rs`) |
| 9 | Logger rotation vs append race; full payout address leaked to logs via `Command` debug | FIXED — single-writer lock serialises rotation+append, `z01…` redaction, command logged without address |
| 10 | Config had flat fields only | FIXED backward-compatible — nested `[watchdog][restart][monitoring][logging]` with defaults; old flat config (without nested sections) remains valid and legacy values are honoured |

## Wallet (`wallet.py`, `test_wallet.py`)

Unchanged. Wallet test suite: **63 tests OK (1 skipped)**. Existing security notes
retained: seed not saved by default, `--save-seed` /
`--auto-passphrase` are opt-in; `chmod 0600` is not equivalent to Windows ACLs (UNVERIFIED
fix outside the scope of this code, not claimed as equivalent).

## What is NOT claimed

- Live Pool API responses (403 during audit) — field schema marked tolerant + UNVERIFIED.
- `cargo clippy` — component not installed on local toolchain; not run,
  not claimed to pass.
- Device detection/benchmark continues to delegate to the official `z0-miner devices|benchmark`
  commands (no manager-side CUDA→Vulkan→CPU bypass path).
