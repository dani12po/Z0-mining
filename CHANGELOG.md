# Changelog

## 0.2.0 — 2026-12-12

- Parser output official miner ditulis ulang untuk format aktual (`KH/s`, `avg`, `up Ns`, `shares sent/ok/bad`, `quantus/z0 blocks`); counter kumulatif disimpan sebagai nilai terakhir.
- Field baru: network, pool, lane, worker ID penuh, payout (teredaksi di tampilan/log), engine/GPU/backend, koneksi pool.
- `src/pool_api.rs`: client read-only Pool API resmi (`/api/miner/{worker_id}` dkk.), polling konservatif default 30 dtk, penanganan 429 + Retry-After, parser toleran.
- `status --json` dan dashboard sesi dari data miner + Pool API snapshot.
- Downloader/updater: GitHub Releases API, checksum dari digest asset/`SHA256SUMS`, verifikasi sebelum ekstrak, batas ukuran, atomic replace dengan rollback + backup, metadata `bin/install.json`; platform tanpa release resmi ditolak.
- Restart manager: exponential backoff, reset setelah runtime stabil, circuit breaker kegagalan beruntun.
- Instance lock atomik (`create_new`) mencegah duplicate manager/miner.
- Logger single-writer, redaksi payout, limit ukuran/jumlah file dari config.
- Config nested `[watchdog] [restart] [monitoring] [logging]` — config lama tetap kompatibel.
- `config.toml.example`, `AUDIT_REPORT.md`, `TEST_REPORT.md`.

## 0.1.0

- Manager awal: setup binary v1.0.0 hardcoded, parser sederhana, restart backoff dasar, watchdog timeout, logger harian/size-rotation, wallet utility Python.
