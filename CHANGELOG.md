# Changelog

## 0.2.0 — 2026-12-12

- Official miner parser output rewritten for the actual format (`KH/s`, `avg`, `up Ns`, `shares sent/ok/bad`, `quantus/z0 blocks`); cumulative counters stored as the last seen value.
- New fields: network, pool, lane, full worker ID, payout (redacted in display/logs), engine/GPU/backend, pool connection.
- `src/pool_api.rs`: read-only official Pool API client (`/api/miner/{worker_id}` etc.), conservative polling default of 30 s, 429 + Retry-After handling, tolerant parser.
- `status --json` and session dashboard from miner data + Pool API snapshot.
- Downloader/updater: GitHub Releases API, checksum from asset digest/`SHA256SUMS`, verification before extraction, size limit, atomic replace with rollback + backup, `bin/install.json` metadata; platforms without an official release are rejected.
- Restart manager: exponential backoff, reset after stable runtime, consecutive-failure circuit breaker.
- Atomic instance lock (`create_new`) prevents duplicate manager/miner processes.
- Single-writer logger, payout redaction, file size/count limits from config.
- Nested config `[watchdog] [restart] [monitoring] [logging]` — old flat config remains compatible.
- `config.toml.example`, `AUDIT_REPORT.md`, `TEST_REPORT.md`.

## 0.1.0

- Initial manager: hardcoded v1.0.0 binary setup, simple parser, basic restart backoff, watchdog timeout, daily/size-rotation logger, Python wallet utility.
