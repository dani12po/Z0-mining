# AUDIT REPORT — Z0-MINE v0.2.0 (2026-12-12)

Sumber resmi diverifikasi: GitHub Releases API z0-Network/z0-Miner v1.0.0
(asset windows `.zip` sha256 `d2a1a594…84781`, linux `.tar.gz` sha256
`af9fc442…040f0`, asset `SHA256SUMS` ada) dan fixture nyata `logs/miner.log`.

## Temuan & perbaikan

| # | Temuan | Status |
|---|--------|--------|
| 1 | Parser hanya kenal `kH/s`, tidak `KH/s`; cari `accepted` padahal miner pakai `ok/bad`; counter kumulatif dijumlah per baris | FIXED — `src/display.rs` parse format asli, simpan nilai terakhir, tests fixture nyata |
| 2 | Worker ID (`z0w….RIG`), pool, lane, payout, engine/GPU/backend, network, blocks tidak lengkap | FIXED — semua diparse dari baris registrasi/engine/connecting |
| 3 | Tidak ada integrasi Pool API | FIXED (parsial live) — `src/pool_api.rs` read-only, polling ≥30s, hormati 429/Retry-After. **UNVERIFIED live:** `pool.z0.network/api/*` menjawab 403 dari lingkungan audit; parser toleran field tambahan, kegagalan dilaporkan apa adanya |
| 4 | Updater menghapus binary lama sebelum verifikasi; checksum versi baru bisa di-skip via prompt interaktif; versi asset hardcoded | FIXED — `src/setup.rs`: GitHub Releases API, digest asset / `SHA256SUMS`, download ke tempdir (batas 512MB), verifikasi sebelum ekstrak, staged + atomic replace + rollback, metadata `bin/install.json`, platform tanpa release resmi ditolak eksplisit (macOS dll.) |
| 5 | Binary existing hanya dicek ada | FIXED — hash diverifikasi vs metadata; tanpa metadata dicatat baseline `verified=false` (provenance UNVERIFIED) |
| 6 | Restart: backoff tanpa reset stabil, tanpa circuit breaker, reason/exit code hilang | FIXED — `src/miner.rs`: reset setelah `stable_runtime_seconds`, circuit breaker `max_consecutive_failures`, counter restart |
| 7 | Watchdog hanya timeout output | IMPROVED — dapat dimatikan/dikonfigurasi; tidak restart hanya karena belum ada share; tetap berbasis tidak-adanya-output > timeout (miner resmi output tiap ±10s) |
| 8 | Lock file plain tidak mencegah duplikat; race cleanup | FIXED — `InstanceLock` `create_new` atomik + Drop cleanup bila pid cocok (`src/status.rs`) |
| 9 | Logger race rotasi vs append; payout address penuh ikut log via `Command` debug | FIXED — single-writer lock menahan rotasi+append, redaksi `z01…`, log perintah tanpa alamat |
| 10 | Config hanya field flat | FIXED backward-compatible — nested `[watchdog][restart][monitoring][logging]` dengan default; config lama (tanpa nested) tetap valid & nilai legacy dihormati |

## Wallet (`wallet.py`, `test_wallet.py`)

Tidak diubah. Test suite wallet: **63 tests OK (1 skipped)**. Catatan keamanan
existing dipertahankan: seed tidak disimpan default, `--save-seed` /
`--auto-passphrase` opt-in; `chmod 0600` tidak setara ACL Windows (UNVERIFIED
perbaikan di luar scope kode ini, tidak diklaim setara).

## Yang TIDAK diklaim

- Respons live Pool API (403 saat audit) — skema field ditandai toleran + UNVERIFIED.
- `cargo clippy` — komponen tidak terpasang di toolchain lokal; tidak dijalankan,
  tidak diklaim lolos.
- Device detection/benchmark tetap mendelegasikan ke `z0-miner devices|benchmark`
  resmi (tidak ada path CUDA→Vulkan→CPU bypass buatan manager).
