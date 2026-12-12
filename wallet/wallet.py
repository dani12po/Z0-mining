"""
wallet.py — Pembungkus z0-wallet resmi untuk z0-mine.

Perintah:
    python wallet.py create [--name NAMA] [--auto-passphrase] [--save-seed]
    python wallet.py list
    python wallet.py address [--wallet-name N] [--set ALAMAT]
    python wallet.py backup  [--wallet-name N]
    python wallet.py view-key [--wallet-name N] [--full]
    python wallet.py check   [--wallet-name N]

Struktur folder:
    wallet/
      wallet-1/
        wallet.json        ← file wallet terenkripsi (z0-wallet)
        backup.json        ← backup publik (z0-wallet)
        recovery.key       ← recovery key (z0-wallet) — simpan TERPISAH dari backup
        info.json          ← metadata publik (alamat, tanggal, dll) — TANPA seed/passphrase
        passphrase.txt     ← HANYA ada jika --auto-passphrase; izin 0600
      wallet-2/
        ...

Aturan keamanan:
    - Seed 24 kata TIDAK ditangkap script. create dijalankan tanpa capture stdio.
    - Passphrase sementara: tempfile 0600, dihapus di finally.
    - info.json TIDAK memuat seed, private key, atau passphrase.
    - Binary hanya dari z0-Network/z0 releases, verifikasi SHA-256 wajib.
    - secrets hanya untuk --auto-passphrase (enkripsi file lokal).
"""

from __future__ import annotations

import argparse
import datetime
import hashlib
import json
import os
import pathlib
import platform
import re
import secrets
import shutil
import stat
import subprocess
import sys
import tarfile
import tempfile
import urllib.error
import urllib.request
import zipfile
from typing import Optional

# ---------------------------------------------------------------------------
# Konstanta
# ---------------------------------------------------------------------------

VERSION        = "0.2.0"
WALLET_VERSION = "1.0.0"
Z0_RELEASE_TAG = "v1.0.0"
Z0_GITHUB_BASE = "https://github.com/z0-Network/z0/releases/download"

ARCHIVES = {
    "windows": "z0-1.0.0-ge326b91-x86_64-windows-gnu.zip",
    "linux":   "z0-1.0.0-ge326b91-x86_64-linux-gnu.tar.gz",
}

# SHA-256 dari GitHub API (field digest pada release assets) — terverifikasi
SHA256_ARCHIVES = {
    "windows": "4636c7d15572dfb46c33a7c50fa55106d2d151404bea21a6d62032f9b7884be8",
    "linux":   "88060764f95eb1a79f1d0bad7b9e834498c272c1e357776c52b604b2ff2024e3",
}

BIN_DIR     = pathlib.Path("bin")
WALLET_DIR  = pathlib.Path("wallet")
CONFIG_TOML = pathlib.Path("config.toml")

# Binary yang dibutuhkan per platform
REQUIRED_BINS = {
    "windows": ["z0-wallet.exe", "pa2-prover.exe"],
    "linux":   ["z0-wallet",     "pa2-prover"],
}

# Panjang alamat yang valid
ADDR_SHORT_MIN = 62
ADDR_SHORT_MAX = 70
ADDR_LONG_MIN  = 200   # long form ~2873 karakter


# ---------------------------------------------------------------------------
# Platform
# ---------------------------------------------------------------------------

def detect_platform() -> str:
    s = platform.system().lower()
    if s == "windows":
        return "windows"
    if s == "linux":
        return "linux"
    raise SystemExit(
        f"Platform '{platform.system()}' belum didukung. "
        "Gunakan Windows x64 atau Linux x86_64."
    )


def bin_path(name_no_ext: str) -> pathlib.Path:
    plat = detect_platform()
    ext  = ".exe" if plat == "windows" else ""
    return BIN_DIR / f"{name_no_ext}{ext}"


def wallet_exe()  -> pathlib.Path: return bin_path("z0-wallet")
def prover_exe()  -> pathlib.Path: return bin_path("pa2-prover")


# ---------------------------------------------------------------------------
# Validasi alamat
# ---------------------------------------------------------------------------

_ADDR_RE = re.compile(r'^[a-zA-Z0-9]+$')

def validate_address(addr: str) -> tuple[bool, str]:
    if not addr.startswith("z01"):
        return False, f"Harus diawali 'z01', bukan '{addr[:10]}'"
    if not _ADDR_RE.match(addr):
        return False, "Karakter tidak valid (hanya alfanumerik)."
    n = len(addr)
    if ADDR_SHORT_MIN <= n <= ADDR_SHORT_MAX:
        return True, ""
    if n >= ADDR_LONG_MIN:
        return True, ""
    return False, (
        f"Panjang {n} tidak valid. "
        f"Short: {ADDR_SHORT_MIN}–{ADDR_SHORT_MAX}, long: ≥{ADDR_LONG_MIN}."
    )


# ---------------------------------------------------------------------------
# SHA-256
# ---------------------------------------------------------------------------

def sha256_file(path: pathlib.Path) -> str:
    h = hashlib.sha256()
    with open(path, "rb") as f:
        while chunk := f.read(1 << 20):
            h.update(chunk)
    return h.hexdigest()


def verify_checksum(path: pathlib.Path, expected: str) -> None:
    print(f"  Memverifikasi checksum {path.name}...", end=" ", flush=True)
    actual = sha256_file(path)
    if actual.lower() != expected.lower():
        path.unlink(missing_ok=True)
        raise SystemExit(
            f"\n✗ Checksum tidak cocok!\n"
            f"  Diharapkan : {expected}\n"
            f"  Aktual     : {actual}\n"
            f"  File {path.name} dihapus."
        )
    print("✓")


# ---------------------------------------------------------------------------
# Download & ekstrak binary
# ---------------------------------------------------------------------------

def download_with_progress(url: str, dest: pathlib.Path) -> None:
    print(f"  ⬇  {url}")
    try:
        req = urllib.request.Request(
            url, headers={"User-Agent": f"z0-mine-wallet/{VERSION}"}
        )
        with urllib.request.urlopen(req) as resp, open(dest, "wb") as f:
            total = int(resp.headers.get("Content-Length", 0))
            downloaded = 0
            while chunk := resp.read(1 << 20):
                f.write(chunk)
                downloaded += len(chunk)
                if total:
                    pct = downloaded * 100 // total
                    print(
                        f"\r     {downloaded/1_048_576:.1f}/{total/1_048_576:.1f} MB"
                        f"  ({pct}%)",
                        end="", flush=True,
                    )
            print()
    except urllib.error.URLError as e:
        raise SystemExit(f"✗ Gagal mengunduh {url}: {e}")


def _extract_one(archive: pathlib.Path, basename: str, dest: pathlib.Path,
                 plat: str) -> None:
    """Ekstrak satu binary (berdasarkan nama file) dari arsip ke dest."""
    print(f"  Mengekstrak {basename} ke {dest}...", end=" ", flush=True)
    found = False

    if plat == "windows":
        with zipfile.ZipFile(archive) as zf:
            for name in zf.namelist():
                if name.replace("\\", "/").rstrip("/").split("/")[-1] == basename:
                    with zf.open(name) as src, open(dest, "wb") as out:
                        shutil.copyfileobj(src, out)
                    found = True
                    break
    else:
        with tarfile.open(archive, "r:gz") as tf:
            for member in tf.getmembers():
                if member.name.rstrip("/").split("/")[-1] == basename and member.isfile():
                    src = tf.extractfile(member)
                    if src:
                        with open(dest, "wb") as out:
                            shutil.copyfileobj(src, out)
                        found = True
                        break

    if not found:
        raise SystemExit(
            f"✗ '{basename}' tidak ditemukan dalam arsip. "
            "Periksa apakah arsip yang diunduh lengkap."
        )

    if plat != "windows":
        dest.chmod(dest.stat().st_mode | stat.S_IXUSR | stat.S_IXGRP | stat.S_IXOTH)

    print("✓")


def ensure_binaries(force: bool = False) -> None:
    """
    Pastikan z0-wallet dan pa2-prover ada di bin/.
    Jika salah satu kurang, unduh arsip, verifikasi SHA-256, lalu ekstrak.
    """
    plat     = detect_platform()
    required = REQUIRED_BINS[plat]
    missing  = [n for n in required if not (BIN_DIR / n).exists()]

    if not missing and not force:
        return

    BIN_DIR.mkdir(parents=True, exist_ok=True)

    if missing:
        print(f"\nBinary yang dibutuhkan belum ada: {', '.join(missing)}")

    archive_name = ARCHIVES[plat]
    expected_sha = SHA256_ARCHIVES[plat]
    url          = f"{Z0_GITHUB_BASE}/{Z0_RELEASE_TAG}/{archive_name}"
    archive_path = pathlib.Path(archive_name)

    print(f"Mengunduh z0 v{WALLET_VERSION} ({plat})...")
    download_with_progress(url, archive_path)

    try:
        verify_checksum(archive_path, expected_sha)
        for name in required:
            dest = BIN_DIR / name
            if not dest.exists() or force:
                _extract_one(archive_path, name, dest, plat)
    finally:
        archive_path.unlink(missing_ok=True)

    print(f"✓ Binary siap di {BIN_DIR}/")


# ---------------------------------------------------------------------------
# Config.toml
# ---------------------------------------------------------------------------

def read_config_raw() -> str:
    return CONFIG_TOML.read_text(encoding="utf-8") if CONFIG_TOML.exists() else ""


def get_config_address() -> Optional[str]:
    for line in read_config_raw().splitlines():
        m = re.match(r'^\s*address\s*=\s*"([^"]+)"', line)
        if m:
            return m.group(1)
    return None


def set_config_address(addr: str) -> None:
    if CONFIG_TOML.exists():
        shutil.copy2(CONFIG_TOML, str(CONFIG_TOML) + ".bak")
        print("  Backup config → config.toml.bak")
    raw      = read_config_raw()
    new_line = f'address = "{addr}"'
    if re.search(r'^\s*address\s*=', raw, re.MULTILINE):
        new_raw = re.sub(r'^\s*address\s*=.*$', new_line, raw, flags=re.MULTILINE)
    else:
        new_raw = new_line + "\n" + raw
    CONFIG_TOML.write_text(new_raw, encoding="utf-8")
    print("  ✓ Alamat disimpan ke config.toml")


# ---------------------------------------------------------------------------
# Izin file
# ---------------------------------------------------------------------------

def set_600(path: pathlib.Path) -> None:
    if platform.system() != "Windows":
        path.chmod(stat.S_IRUSR | stat.S_IWUSR)


# ---------------------------------------------------------------------------
# Folder wallet
# ---------------------------------------------------------------------------

def next_wallet_name() -> str:
    """Kembalikan 'wallet-1', 'wallet-2', ... yang belum ada."""
    i = 1
    while True:
        name = f"wallet-{i}"
        if not (WALLET_DIR / name).exists():
            return name
        i += 1


def wallet_folder(name: str) -> pathlib.Path:
    return WALLET_DIR / name


def all_wallet_names() -> list[str]:
    """Kembalikan semua nama wallet yang ada di wallet/, urut."""
    if not WALLET_DIR.exists():
        return []
    names = sorted(
        d.name for d in WALLET_DIR.iterdir()
        if d.is_dir() and (d / "info.json").exists()
    )
    return names


def resolve_wallet_name(name_arg: Optional[str]) -> str:
    """
    Pilih wallet berdasarkan argumen atau default (satu-satunya / terbaru).
    Raise SystemExit jika ambigu atau tidak ada.
    """
    names = all_wallet_names()
    if not names:
        raise SystemExit(
            "Belum ada wallet. Jalankan: python wallet.py create"
        )
    if name_arg:
        # Izinkan angka saja: "1" → "wallet-1"
        candidate = name_arg if name_arg.startswith("wallet-") else f"wallet-{name_arg}"
        if candidate not in names:
            raise SystemExit(
                f"Wallet '{candidate}' tidak ditemukan.\n"
                f"Wallet yang ada: {', '.join(names)}"
            )
        return candidate
    if len(names) == 1:
        return names[0]
    # Lebih dari satu — tanya
    print("\nWallet yang tersedia:")
    for n in names:
        info = load_info(wallet_folder(n))
        addr = info.get("address_short", "") or info.get("address_long", "")[:20] + "..."
        print(f"  {n}  {addr}")
    choice = input("Pilih nama wallet: ").strip()
    return resolve_wallet_name(choice)


def load_info(folder: pathlib.Path) -> dict:
    p = folder / "info.json"
    if not p.exists():
        return {}
    try:
        return json.loads(p.read_text(encoding="utf-8"))
    except Exception:
        return {}


def write_info(folder: pathlib.Path, data: dict) -> None:
    # Pastikan tidak ada field sensitif
    for bad in ("seed", "phrase", "mnemonic", "passphrase", "private_key", "secret"):
        if bad in data:
            raise ValueError(f"info.json tidak boleh memuat field '{bad}'")
    p = folder / "info.json"
    p.write_text(json.dumps(data, indent=2, ensure_ascii=False), encoding="utf-8")


# ---------------------------------------------------------------------------
# Passphrase helper
# ---------------------------------------------------------------------------

def _passphrase_file_path(folder: pathlib.Path) -> pathlib.Path:
    return folder / "passphrase.txt"


def read_saved_passphrase(folder: pathlib.Path) -> Optional[str]:
    """Baca passphrase dari passphrase.txt jika ada."""
    p = _passphrase_file_path(folder)
    if p.exists():
        return p.read_text(encoding="utf-8").splitlines()[0].strip()
    return None


def ask_passphrase(confirm: bool = True) -> str:
    """Tanya passphrase via getpass. Konfirmasi jika confirm=True."""
    import getpass
    while True:
        pw = getpass.getpass("Passphrase wallet      : ")
        if not pw:
            print("  Passphrase tidak boleh kosong.")
            continue
        if confirm:
            pw2 = getpass.getpass("Ulangi passphrase      : ")
            if pw != pw2:
                print("  Passphrase tidak cocok, coba lagi.")
                continue
        return pw


def _write_tmp_passphrase(pw: str) -> pathlib.Path:
    """Tulis passphrase ke tempfile 0600. Caller wajib hapus di finally."""
    fd, tmp = tempfile.mkstemp()
    p = pathlib.Path(tmp)
    try:
        os.write(fd, pw.encode())
    finally:
        os.close(fd)
    set_600(p)
    return p


def with_passphrase_file(folder: pathlib.Path, need_confirm: bool = False):
    """
    Context manager: kembalikan path tempfile passphrase.
    Baca dari passphrase.txt jika ada, atau tanya via getpass.
    Hapus tempfile di finally.
    """
    class _Ctx:
        def __enter__(self_):
            pw = read_saved_passphrase(folder)
            if pw is None:
                pw = ask_passphrase(confirm=need_confirm)
            self_._tmp = _write_tmp_passphrase(pw)
            return self_._tmp

        def __exit__(self_, *_):
            if self_._tmp and self_._tmp.exists():
                self_._tmp.unlink(missing_ok=True)

    return _Ctx()


# ---------------------------------------------------------------------------
# Parse output `z0-wallet address`
# ---------------------------------------------------------------------------

_LONG_ADDR_RE  = re.compile(r'\b(z01[a-z0-9]{59,})\b')
_SHORT_ADDR_RE = re.compile(r'\b(z01[a-z0-9]{59,70})\b')

def parse_address_output(text: str) -> tuple[str, str]:
    """
    Parse output `z0-wallet address --network main`.
    Kembalikan (long_address, short_address). Kosong jika tidak ditemukan.

    Format output yang diharapkan (dari --help dan contoh nyata):
        address (N characters): z01...
        short address (N characters): z01...
    atau hanya satu baris alamat.
    """
    long_addr  = ""
    short_addr = ""

    for line in text.splitlines():
        line_l = line.lower()
        # Cari semua token yang terlihat seperti alamat z01...
        matches = _LONG_ADDR_RE.findall(line)
        if not matches:
            continue
        addr = matches[0]
        n    = len(addr)
        if "short" in line_l:
            if ADDR_SHORT_MIN <= n <= ADDR_SHORT_MAX:
                short_addr = addr
        else:
            if n >= ADDR_LONG_MIN:
                long_addr = addr
            elif ADDR_SHORT_MIN <= n <= ADDR_SHORT_MAX and not short_addr:
                short_addr = addr

    return long_addr, short_addr


# ---------------------------------------------------------------------------
# Subcommand: create
# ---------------------------------------------------------------------------

def cmd_create(args: argparse.Namespace) -> None:
    """
    Buat wallet baru.
    - Nama folder auto: wallet-1, wallet-2, ...
    - Binary z0-wallet + pa2-prover di-ensure dulu.
    - Seed 24 kata tampil di TTY user, TIDAK di-capture script.
    - Setelah sukses: jalankan `address` offline, tulis info.json, tawarkan config.toml.
    """
    # 1. Tentukan nama dan folder
    name   = args.name if args.name else next_wallet_name()
    folder = wallet_folder(name)
    if folder.exists():
        raise SystemExit(
            f"Folder '{folder}' sudah ada. Gunakan --name untuk nama lain."
        )
    folder.mkdir(parents=True)

    wallet_file   = folder / "wallet.json"
    backup_file   = folder / "backup.json"
    recovery_file = folder / "recovery.key"

    # 2. Pastikan binary
    ensure_binaries()

    # 3. Peringatan seed (ringkas)
    print()
    print("┌──────────────────────────────────────────────────────┐")
    print("│  ⚠  24 KATA PEMULIHAN akan ditampilkan SEKALI saja.  │")
    print("│  Tulis di kertas sekarang. Jangan foto / simpan      │")
    print("│  di cloud / kirim ke siapapun termasuk AI.           │")
    print("└──────────────────────────────────────────────────────┘")
    print()

    # 4. Passphrase
    if args.auto_passphrase:
        pw = secrets.token_urlsafe(24)
        pf = _passphrase_file_path(folder)
        pf.write_text(pw, encoding="utf-8")
        set_600(pf)
        print(f"  Passphrase acak disimpan ke: {pf}")
        print("  ⚠  Siapa pun yang punya file ini bisa buka wallet.")
        print("     Jangan di-commit atau sync ke cloud.")
        print()
    else:
        pw = ask_passphrase(confirm=True)

    # 5. Jalankan create — TANPA capture stdio (seed tampil di terminal user)
    tmp_pw: Optional[pathlib.Path] = None
    result = None
    try:
        tmp_pw = _write_tmp_passphrase(pw)
        pw     = ""   # hapus dari memori

        cmd = [
            str(wallet_exe()),
            "--wallet",          str(wallet_file),
            "--passphrase-file", str(tmp_pw),
            "create",
            "--network",         "z0-main",
            "--backup-out",      str(backup_file),
            "--recovery-key-out", str(recovery_file),
        ]
        print(f"Membuat wallet '{name}'...")
        print()
        # subprocess.run TANPA stdout=/stderr=/stdin=/capture_output
        result = subprocess.run(cmd)

    finally:
        if tmp_pw and tmp_pw.exists():
            tmp_pw.unlink(missing_ok=True)

    if result is None or result.returncode != 0:
        # Bersihkan folder kosong
        shutil.rmtree(folder, ignore_errors=True)
        raise SystemExit(
            f"\n✗ z0-wallet create keluar dengan kode "
            f"{result.returncode if result else '?'}.\n"
            f"  Pastikan pa2-prover ada di {BIN_DIR}/."
        )

    # Set izin
    for f in [wallet_file, backup_file, recovery_file]:
        if f.exists():
            set_600(f)

    # 6. Ambil alamat (offline, menggunakan pa2-prover di sebelah wallet)
    print()
    print("Mengambil alamat wallet...")
    long_addr, short_addr = _get_address_offline(folder)

    # 7. Tulis info.json (TANPA seed/passphrase)
    info: dict = {
        "name":          name,
        "network":       "z0-main",
        "created_at":    datetime.datetime.now().strftime("%Y-%m-%dT%H:%M:%S"),
        "address_long":  long_addr,
        "address_short": short_addr,
        "wallet_file":   str(wallet_file),
        "backup_file":   str(backup_file),
        "recovery_key_file": str(recovery_file),
        "note_version":  3,
    }
    write_info(folder, info)

    # 8. Tampilkan hasil
    print()
    print("╔═══════════════════════════════════════════════════════╗")
    print("║           ✓ Wallet berhasil dibuat!                  ║")
    print("╚═══════════════════════════════════════════════════════╝")
    print(f"  Folder       : {folder}/")
    print(f"  Wallet file  : {wallet_file}")
    if long_addr:
        disp = long_addr[:60] + "..." if len(long_addr) > 63 else long_addr
        print(f"  Long address : {disp}")
        print(f"               ({len(long_addr)} karakter)")
    if short_addr:
        print(f"  Short address: {short_addr}")
    print()

    # 9. Tawarkan simpan ke config.toml
    save_addr = long_addr or short_addr
    if save_addr:
        ok, _ = validate_address(save_addr)
        if ok:
            ans = input("Pakai alamat ini untuk mining (simpan ke config.toml)? [Y/n]: ").strip().lower()
            if ans in ("", "y", "ya", "yes"):
                set_config_address(save_addr)
                print("  ✓ Siap mining. Jalankan: cargo run --release")
    else:
        print("  ⚠  Alamat belum bisa diambil otomatis.")
        print(f"     Jalankan: python wallet.py address --wallet-name {name}")

    # 10. Peringatan akhir
    print()
    print("⚠  Peringatan keamanan:")
    print(f"   • Pindahkan {recovery_file.name} ke tempat TERPISAH dari {backup_file.name}.")
    print("   • Keduanya bersama = kendali penuh atas wallet.")
    print("   • 24 kata yang tadi tampil — tulis di kertas, simpan aman.")

    # 11. --save-seed (opsional, hanya jika eksplisit diminta)
    if getattr(args, "save_seed", False):
        _save_seed(folder)


def _get_address_offline(folder: pathlib.Path) -> tuple[str, str]:
    """
    Jalankan `z0-wallet address --network main` (offline, butuh pa2-prover).
    Kembalikan (long_addr, short_addr). Kosong jika gagal.
    """
    with with_passphrase_file(folder) as tmp_pw:
        cmd = [
            str(wallet_exe()),
            "--wallet",          str(folder / "wallet.json"),
            "--passphrase-file", str(tmp_pw),
            "address",
            "--network",         "main",
            "--binding-prover",  str(prover_exe()),
        ]
        try:
            result = subprocess.run(
                cmd,
                capture_output=True,
                text=True,
                timeout=120,
            )
        except subprocess.TimeoutExpired:
            print("  ⚠  Timeout saat mengambil alamat.")
            return "", ""

    if result.returncode != 0:
        print("  ⚠  z0-wallet address gagal:")
        print(f"     {result.stderr.strip()[:300]}")
        return "", ""

    return parse_address_output(result.stdout + result.stderr)


def _save_seed(folder: pathlib.Path) -> None:
    """
    --save-seed: jalankan show-phrase, simpan ke seed.txt izin 0600.
    Default MATI — hanya jika user eksplisit pass flag ini.
    """
    name = folder.name
    print()
    print("╔══════════════════════════════════════════════════════════╗")
    print("║  ⚠  --save-seed: seed akan ditulis ke seed.txt          ║")
    print("║  Siapa pun yang punya file ini bisa mengambil semua dana.║")
    print("║  Jangan di-commit, jangan sync cloud.                    ║")
    print("╚══════════════════════════════════════════════════════════╝")
    confirm = input(f"Ketik nama wallet '{name}' untuk konfirmasi: ").strip()
    if confirm != name:
        print("  Dibatalkan.")
        return

    with with_passphrase_file(folder) as tmp_pw:
        result = subprocess.run(
            [
                str(wallet_exe()),
                "--wallet",          str(folder / "wallet.json"),
                "--passphrase-file", str(tmp_pw),
                "show-phrase",
            ],
            capture_output=True,
            text=True,
            timeout=30,
        )

    if result.returncode != 0:
        print(f"  ✗ show-phrase gagal: {result.stderr.strip()[:200]}")
        return

    seed_file = folder / "seed.txt"
    seed_file.write_text(result.stdout, encoding="utf-8")
    set_600(seed_file)
    print(f"  Seed disimpan ke {seed_file} (izin 0600).")
    print("  ⚠  Jangan pernah commit atau upload file ini!")


# ---------------------------------------------------------------------------
# Subcommand: list
# ---------------------------------------------------------------------------

def cmd_list(_args: argparse.Namespace) -> None:
    names = all_wallet_names()

    # Migrasi aman: abaikan wallets.json lama jika ada
    old_index = pathlib.Path("wallets.json")
    if old_index.exists() and not names:
        print("ℹ  wallets.json lama ditemukan tapi folder wallet/ kosong.")
        print("   Jalankan 'python wallet.py create' untuk membuat wallet baru.")
        return

    print()
    print("┌────────────────────────────────────────────────────────────────┐")
    print("│                     Daftar Wallet Z0                          │")
    print("└────────────────────────────────────────────────────────────────┘")
    if not names:
        print("  (belum ada wallet — jalankan: python wallet.py create)")
        return
    print()
    for n in names:
        info   = load_info(wallet_folder(n))
        short  = info.get("address_short", "")
        long_a = info.get("address_long",  "")
        addr   = short or (long_a[:30] + "..." if long_a else "(belum ada alamat)")
        date   = info.get("created_at", "")
        print(f"  {n:<12}  {addr:<35}  {date}")
    print()
    print(f"  Folder: {WALLET_DIR.resolve()}/")


# ---------------------------------------------------------------------------
# Subcommand: address
# ---------------------------------------------------------------------------

def cmd_address(args: argparse.Namespace) -> None:
    if getattr(args, "set_addr", None):
        _address_set(args.set_addr)
        return

    name   = resolve_wallet_name(getattr(args, "wallet_name", None))
    folder = wallet_folder(name)

    print(f"\nMengambil alamat untuk '{name}'...")
    long_addr, short_addr = _get_address_offline(folder)

    if not long_addr and not short_addr:
        raise SystemExit(
            "Gagal mengambil alamat.\n"
            "Pastikan pa2-prover ada di bin/ dan passphrase benar."
        )

    # Perbarui info.json
    info = load_info(folder)
    if long_addr:
        info["address_long"]  = long_addr
    if short_addr:
        info["address_short"] = short_addr
    write_info(folder, info)

    print()
    if long_addr:
        print(f"Long address  : {long_addr[:60]}{'...' if len(long_addr)>60 else ''}")
        print(f"              ({len(long_addr)} karakter)")
    if short_addr:
        print(f"Short address : {short_addr}")
    print()

    save_addr = long_addr or short_addr
    ok, _ = validate_address(save_addr) if save_addr else (False, "")
    if ok:
        ans = input("Simpan ke config.toml? [Y/n]: ").strip().lower()
        if ans in ("", "y", "ya", "yes"):
            set_config_address(save_addr)


def _address_set(addr: str) -> None:
    ok, err = validate_address(addr)
    if not ok:
        raise SystemExit(f"✗ Alamat tidak valid: {err}")
    print(f"\nAlamat: {addr[:60]}{'...' if len(addr)>60 else ''}")
    ans = input("Simpan ke config.toml? [Y/n]: ").strip().lower()
    if ans not in ("", "y", "ya", "yes"):
        raise SystemExit("Dibatalkan.")
    set_config_address(addr)


# ---------------------------------------------------------------------------
# Subcommand: backup
# ---------------------------------------------------------------------------

def cmd_backup(args: argparse.Namespace) -> None:
    name   = resolve_wallet_name(getattr(args, "wallet_name", None))
    folder = wallet_folder(name)

    default_backup  = str(folder / "backup-new.json")
    default_key     = str(folder / "recovery-new.key")
    backup_out = input(f"Lokasi file backup [{default_backup}]: ").strip() or default_backup
    key_out    = input(f"Lokasi recovery key [{default_key}]: ").strip() or default_key

    if pathlib.Path(backup_out).resolve() == pathlib.Path(key_out).resolve():
        raise SystemExit("✗ Backup file dan recovery key harus di lokasi berbeda.")

    with with_passphrase_file(folder) as tmp_pw:
        result = subprocess.run([
            str(wallet_exe()),
            "--wallet",          str(folder / "wallet.json"),
            "--passphrase-file", str(tmp_pw),
            "backup",
            "--backup-out",      backup_out,
            "--recovery-key-out", key_out,
        ])

    if result.returncode != 0:
        raise SystemExit(f"✗ z0-wallet backup keluar dengan kode {result.returncode}.")

    for p in [pathlib.Path(backup_out), pathlib.Path(key_out)]:
        if p.exists():
            set_600(p)

    print(f"\n✓ Backup selesai.")
    print(f"  Backup      : {backup_out}")
    print(f"  Recovery key: {key_out}")
    print("  ⚠  Simpan di dua lokasi TERPISAH.")


# ---------------------------------------------------------------------------
# Subcommand: view-key
# ---------------------------------------------------------------------------

def cmd_view_key(args: argparse.Namespace) -> None:
    name   = resolve_wallet_name(getattr(args, "wallet_name", None))
    folder = wallet_folder(name)
    full   = getattr(args, "full", False)

    default_out = str(folder / "view-key.json")
    out_path = input(f"Lokasi file view key [{default_out}]: ").strip() or default_out

    print("\n⚠  View key adalah RAHASIA. Jaga kerahasiaannya.")
    ans = input("Lanjutkan? [y/N]: ").strip().lower()
    if ans not in ("y", "ya", "yes"):
        raise SystemExit("Dibatalkan.")

    cmd = [
        str(wallet_exe()),
        "--wallet",          str(folder / "wallet.json"),
    ]

    with with_passphrase_file(folder) as tmp_pw:
        cmd += ["--passphrase-file", str(tmp_pw),
                "export-view-key", "--out", out_path]
        if full:
            cmd.append("--full")
        result = subprocess.run(cmd)

    if result.returncode != 0:
        raise SystemExit(f"✗ export-view-key keluar dengan kode {result.returncode}.")

    out = pathlib.Path(out_path)
    if out.exists():
        set_600(out)
    print(f"\n✓ View key → {out_path}")


# ---------------------------------------------------------------------------
# Subcommand: check
# ---------------------------------------------------------------------------

def cmd_check(args: argparse.Namespace) -> None:
    errors: list[str]   = []
    warnings: list[str] = []

    print("\n── z0-mine Wallet Check ──────────────────────────────")
    print()

    # Binary
    _ck("z0-wallet",   wallet_exe().exists(), str(wallet_exe()),  errors,
        f"tidak ada — jalankan 'python wallet.py create'")
    _ck("pa2-prover",  prover_exe().exists(), str(prover_exe()),  errors,
        f"tidak ada — akan diunduh otomatis saat create")

    # Binary version
    if wallet_exe().exists():
        try:
            out = subprocess.run(
                [str(wallet_exe()), "--version"],
                capture_output=True, text=True, timeout=10,
            )
            ver = (out.stdout + out.stderr).strip()
            _ck("Versi z0-wallet", True, ver, [], "")
        except Exception as e:
            warnings.append(f"Tidak bisa cek versi z0-wallet: {e}")

    # Wallets
    names = all_wallet_names()
    _ck("Folder wallet/", WALLET_DIR.exists(), str(WALLET_DIR), warnings,
        "belum ada — jalankan 'python wallet.py create'")

    # Wallet yang diminta
    name_arg = getattr(args, "wallet_name", None)
    if names:
        try:
            name   = resolve_wallet_name(name_arg)
            folder = wallet_folder(name)
            info   = load_info(folder)
            wf     = folder / "wallet.json"
            _ck(f"wallet.json ({name})", wf.exists(), str(wf), errors,
                "tidak ditemukan")
            # Izin Linux
            if wf.exists() and platform.system() != "Windows":
                mode = oct(wf.stat().st_mode)[-3:]
                _ck(f"Izin {name}/wallet.json", mode == "600", mode, warnings,
                    f"izin {mode}, seharusnya 600")
            # Alamat di info.json
            addr = info.get("address_long") or info.get("address_short", "")
            if addr:
                ok, err = validate_address(addr)
                _ck("Alamat di info.json", ok,
                    f"{addr[:30]}... ({len(addr)} kar)", errors if not ok else [], err)
            else:
                warnings.append("Alamat belum ada di info.json — jalankan 'address'")
        except SystemExit:
            pass

    # config.toml
    _ck("config.toml",  CONFIG_TOML.exists(), str(CONFIG_TOML), warnings,
        "belum ada — jalankan 'cargo run --release'")
    if CONFIG_TOML.exists():
        addr = get_config_address()
        if addr:
            ok, err = validate_address(addr)
            _ck("Alamat di config.toml", ok,
                f"{addr[:30]}{'...' if len(addr)>30 else ''}  ({len(addr)} kar)",
                errors if not ok else [], err)
        else:
            warnings.append("Kunci 'address' tidak ada di config.toml")

    print()
    for e in errors:
        print(f"  ✗  {e}")
    for w in warnings:
        print(f"  ⚠  {w}")
    if not errors and not warnings:
        print("  ✓ Semua pengecekan lulus.")
    print()


def _ck(label: str, ok: bool, value: str, issues: list, msg: str) -> None:
    print(f"  {'✓' if ok else '✗'}  {label:<35} {value}")
    if not ok and msg:
        issues.append(f"{label}: {msg}")


# ---------------------------------------------------------------------------
# CLI
# ---------------------------------------------------------------------------

def build_parser() -> argparse.ArgumentParser:
    p = argparse.ArgumentParser(
        prog="wallet.py",
        description="Pembungkus z0-wallet resmi untuk z0-mine.",
        formatter_class=argparse.RawDescriptionHelpFormatter,
        epilog="""
Contoh:
  python wallet.py create
  python wallet.py create --name mining-utama --auto-passphrase
  python wallet.py create --save-seed
  python wallet.py list
  python wallet.py address
  python wallet.py address --wallet-name 1
  python wallet.py address --set z01ALAMAT...
  python wallet.py backup
  python wallet.py check
""",
    )
    p.add_argument("--version", action="version", version=f"z0-mine wallet.py {VERSION}")
    sub = p.add_subparsers(dest="command", metavar="COMMAND")

    # create
    cr = sub.add_parser("create", help="Buat wallet baru (auto-nama)")
    cr.add_argument("--name", default="", help="Nama folder wallet (default: wallet-N)")
    cr.add_argument("--auto-passphrase", action="store_true",
                    help="Generate passphrase acak, simpan ke passphrase.txt (0600)")
    cr.add_argument("--save-seed", action="store_true",
                    help="Simpan seed ke seed.txt (0600) setelah create — RISIKO TINGGI")

    # list
    sub.add_parser("list", help="Tampilkan semua wallet")

    # address
    ad = sub.add_parser("address", help="Ambil/set alamat payout")
    ad.add_argument("--wallet-name", metavar="N",
                    help="Nama atau nomor wallet (default: satu-satunya / terbaru)")
    ad.add_argument("--set", dest="set_addr", metavar="ADDR",
                    help="Set alamat langsung tanpa query binary")

    # backup
    bk = sub.add_parser("backup", help="Backup wallet + recovery key")
    bk.add_argument("--wallet-name", metavar="N")

    # view-key
    vk = sub.add_parser("view-key", help="Export view key")
    vk.add_argument("--wallet-name", metavar="N")
    vk.add_argument("--full", action="store_true",
                    help="Full view key (juga melihat pengeluaran)")

    # check
    ck = sub.add_parser("check", help="Cek binary, wallet, alamat, config")
    ck.add_argument("--wallet-name", metavar="N")

    return p


def main() -> None:
    parser = build_parser()
    args   = parser.parse_args()

    dispatch = {
        "create":   cmd_create,
        "list":     cmd_list,
        "address":  cmd_address,
        "backup":   cmd_backup,
        "view-key": cmd_view_key,
        "check":    cmd_check,
    }

    if args.command not in dispatch:
        parser.print_help()
        sys.exit(0)

    dispatch[args.command](args)


if __name__ == "__main__":
    main()
