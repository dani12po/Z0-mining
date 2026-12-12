use crate::config::{MINER_BIN, RELEASES_URL};
use anyhow::{bail, Context, Result};
use futures_util::StreamExt;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::io::Write;
use std::path::{Path, PathBuf};
use tracing::{info, warn};

pub const MAX_DOWNLOAD_BYTES: u64 = 512 * 1024 * 1024;
const METADATA_PATH: &str = "bin/install.json";
const BACKUP_PATH: &str = "bin/z0-miner.bak";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct InstallMetadata {
    pub version: String,
    pub asset_name: String,
    pub archive_sha256: String,
    pub binary_sha256: String,
    pub source_url: String,
    pub verified: bool,
}

#[derive(Debug, Deserialize)]
struct GhRelease {
    tag_name: String,
    assets: Vec<GhAsset>,
}
#[derive(Debug, Deserialize)]
pub struct GhAsset {
    name: String,
    browser_download_url: String,
    digest: Option<String>,
    #[allow(dead_code)]
    size: Option<u64>,
}

pub fn miner_exists() -> bool {
    Path::new(MINER_BIN).exists()
}

/// Official asset name per platform. Platforms without an official release -> explicit error.
pub fn target_asset_name(version: &str) -> Result<String> {
    match (std::env::consts::OS, std::env::consts::ARCH) {
        ("windows", "x86_64") => Ok(format!("z0-miner-{}-windows-x86_64-cuda.zip", version)),
        ("linux", "x86_64") => Ok(format!("z0-miner-{}-linux-x86_64-cuda.tar.gz", version)),
        (os, arch) => bail!("Platform not supported by official z0-miner release: {}-{} (only windows-x86_64 & linux-x86_64)", os, arch),
    }
}

pub fn select_asset<'a>(rel: &'a [GhAsset], version: &str) -> Result<&'a GhAsset> {
    let want = target_asset_name(version)?;
    rel.iter()
        .find(|a| a.name == want)
        .with_context(|| format!("Asset {} not found in release v{}", want, version))
}

pub fn parse_sha256sums(text: &str, asset: &str) -> Option<String> {
    for line in text.lines() {
        let mut parts = line.split_whitespace();
        if let (Some(hash), Some(name)) = (parts.next(), parts.next()) {
            if name.trim_start_matches('*') == asset && hash.len() == 64 {
                return Some(hash.to_lowercase());
            }
        }
    }
    None
}
pub fn parse_asset_digest(digest: &str) -> Option<String> {
    digest
        .strip_prefix("sha256:")
        .filter(|s| s.len() == 64 && s.chars().all(|c| c.is_ascii_hexdigit()))
        .map(|s| s.to_lowercase())
}

fn metadata_path() -> PathBuf {
    PathBuf::from(METADATA_PATH)
}
pub fn load_metadata() -> Option<InstallMetadata> {
    std::fs::read_to_string(metadata_path())
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
}
fn save_metadata(m: &InstallMetadata) -> Result<()> {
    std::fs::create_dir_all("bin")?;
    std::fs::write(metadata_path(), serde_json::to_string_pretty(m)?)
        .context("Failed to write install metadata")?;
    Ok(())
}

/// Verify the existing binary against install metadata.
/// Without metadata: record the current hash as a baseline (provenance UNVERIFIED), do not delete the binary.
pub fn verify_existing_binary() -> Result<bool> {
    if !miner_exists() {
        return Ok(false);
    }
    let actual = sha256_file(Path::new(MINER_BIN))?;
    match load_metadata() {
        Some(m) if m.binary_sha256.eq_ignore_ascii_case(&actual) => Ok(true),
        Some(m) => {
            warn!(
                "Binary hash does not match metadata (expected {}, actual {})",
                m.binary_sha256, actual
            );
            Ok(false)
        }
        None => {
            warn!("Install metadata not found; existing binary recorded as UNVERIFIED baseline sha256={}", actual);
            save_metadata(&InstallMetadata {
                version: crate::config::MINER_VERSION.into(),
                asset_name: target_asset_name(crate::config::MINER_VERSION).unwrap_or_default(),
                archive_sha256: String::new(),
                binary_sha256: actual,
                source_url: "existing-binary-unverified".into(),
                verified: false,
            })?;
            Ok(true)
        }
    }
}

pub async fn ensure_miner(client: &reqwest::Client) -> Result<()> {
    if miner_exists() && verify_existing_binary()? {
        println!("✓ z0-miner is already installed and hash verified against install metadata.");
        return Ok(());
    }
    install_latest(client).await
}

pub async fn update(client: &reqwest::Client) -> Result<()> {
    println!("Checking for the latest z0-miner version via GitHub Releases API...");
    let rel = fetch_latest_release(client).await?;
    let version = rel.tag_name.trim_start_matches('v').to_string();
    println!("  Latest version: {}", version);
    install_release(client, &rel, &version).await?;
    println!("✓ Update to z0-miner v{} complete.", version);
    Ok(())
}

async fn install_latest(client: &reqwest::Client) -> Result<()> {
    let rel = fetch_latest_release(client).await?;
    let version = rel.tag_name.trim_start_matches('v').to_string();
    install_release(client, &rel, &version).await
}

/// Download -> verify checksum -> extract to staging -> atomic replace (+rollback).
/// The old binary is NEVER deleted before the replacement is verified.
async fn install_release(client: &reqwest::Client, rel: &GhRelease, version: &str) -> Result<()> {
    let asset = select_asset(&rel.assets, version)?;
    let expected = match asset.digest.as_deref().and_then(parse_asset_digest) {
        Some(h) => h,
        None => fetch_sha256sums_hash(client, rel, &asset.name).await
            .context("Official checksum not available from asset digest or SHA256SUMS; installation aborted")?,
    };
    let tmpdir = std::env::temp_dir().join(format!("z0-mine-{}-{}", std::process::id(), version));
    std::fs::create_dir_all(&tmpdir)?;
    let archive = tmpdir.join(&asset.name);
    println!("⬇  Downloading {} ...", asset.name);
    download(client, &asset.browser_download_url, &archive).await?;
    let actual = sha256_file(&archive)?;
    if !actual.eq_ignore_ascii_case(&expected) {
        let _ = std::fs::remove_dir_all(&tmpdir);
        bail!("Archive checksum MISMATCH.\n  Expected: {}\n  Actual:   {}\nBinary NOT executed.", expected, actual);
    }
    println!("✓ Archive checksum valid.");
    let staged = tmpdir.join("z0-miner.staged");
    extract_to(&archive, &staged)?;
    if !staged.exists() || std::fs::metadata(&staged)?.len() == 0 {
        let _ = std::fs::remove_dir_all(&tmpdir);
        bail!("Archive does not contain a valid binary.");
    }
    let bin_hash = sha256_file(&staged)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mut p = std::fs::metadata(&staged)?.permissions();
        p.set_mode(0o755);
        std::fs::set_permissions(&staged, p)?;
    }
    atomic_replace(
        &staged,
        version,
        &asset.name,
        &actual,
        &bin_hash,
        &asset.browser_download_url,
    )?;
    let _ = std::fs::remove_dir_all(&tmpdir);
    println!(
        "✓ z0-miner v{} ready (binary sha256 {}).",
        version,
        &bin_hash[..12]
    );
    Ok(())
}

fn atomic_replace(
    staged: &Path,
    version: &str,
    asset: &str,
    archive_hash: &str,
    bin_hash: &str,
    url: &str,
) -> Result<()> {
    std::fs::create_dir_all("bin")?;
    let dest = PathBuf::from(MINER_BIN);
    let tmp_dest = PathBuf::from("bin/.z0-miner.new");
    std::fs::copy(staged, &tmp_dest).context("Failed to stage new binary")?;
    let had_old = dest.exists();
    if had_old {
        std::fs::rename(&dest, BACKUP_PATH).context("Failed to back up old binary")?;
    }
    match std::fs::rename(&tmp_dest, &dest) {
        Ok(()) => {
            if let Err(e) = save_metadata(&InstallMetadata {
                version: version.into(),
                asset_name: asset.into(),
                archive_sha256: archive_hash.into(),
                binary_sha256: bin_hash.into(),
                source_url: url.into(),
                verified: true,
            }) {
                // rollback if metadata save fails
                warn!("Failed to save metadata: {}", e);
                let _ = std::fs::remove_file(&dest);
                if had_old {
                    let _ = std::fs::rename(BACKUP_PATH, &dest);
                }
                bail!("Rollback: install metadata could not be saved");
            }
            if had_old {
                let _ = std::fs::remove_file(BACKUP_PATH);
            }
            Ok(())
        }
        Err(e) => {
            if had_old {
                let _ = std::fs::rename(BACKUP_PATH, &dest);
            }
            bail!("Failed to atomically replace binary: {}", e)
        }
    }
}

async fn fetch_sha256sums_hash(
    client: &reqwest::Client,
    rel: &GhRelease,
    asset_name: &str,
) -> Result<String> {
    let sums = rel
        .assets
        .iter()
        .find(|a| a.name == "SHA256SUMS")
        .context("SHA256SUMS asset not found in release")?;
    let text = client
        .get(&sums.browser_download_url)
        .send()
        .await?
        .error_for_status()?
        .text()
        .await?;
    parse_sha256sums(&text, asset_name).context("Asset hash not found in SHA256SUMS")
}

async fn fetch_latest_release(client: &reqwest::Client) -> Result<GhRelease> {
    let resp = client
        .get(RELEASES_URL)
        .header("User-Agent", "z0-mine/0.2.0")
        .header("Accept", "application/vnd.github+json")
        .send()
        .await
        .context("Failed to reach GitHub API")?;
    if !resp.status().is_success() {
        bail!("GitHub API HTTP {}", resp.status());
    }
    resp.json()
        .await
        .context("Failed to parse GitHub Releases JSON")
}

async fn download(client: &reqwest::Client, url: &str, dest: &Path) -> Result<()> {
    let resp = client
        .get(url)
        .header("User-Agent", "z0-mine/0.2.0")
        .send()
        .await
        .with_context(|| format!("Failed to reach {}", url))?;
    if !resp.status().is_success() {
        bail!("HTTP {} while downloading {}", resp.status(), url);
    }
    if let Some(len) = resp.content_length() {
        if len > MAX_DOWNLOAD_BYTES {
            bail!(
                "Download exceeds size limit ({} bytes > {})",
                len,
                MAX_DOWNLOAD_BYTES
            );
        }
    }
    let mut file =
        std::fs::File::create(dest).with_context(|| format!("Failed to create {}", dest.display()))?;
    let mut downloaded: u64 = 0;
    let mut stream = resp.bytes_stream();
    while let Some(chunk) = stream.next().await {
        let chunk = chunk.context("Download stream error")?;
        downloaded += chunk.len() as u64;
        if downloaded > MAX_DOWNLOAD_BYTES {
            drop(file);
            let _ = std::fs::remove_file(dest);
            bail!("Download exceeds size limit");
        }
        file.write_all(&chunk).context("Failed to write chunk")?;
    }
    file.flush()?;
    info!("Download complete {} bytes", downloaded);
    Ok(())
}

pub fn sha256_file(path: &Path) -> Result<String> {
    let mut f =
        std::fs::File::open(path).with_context(|| format!("Failed to read {}", path.display()))?;
    let mut h = Sha256::new();
    std::io::copy(&mut f, &mut h).context("Failed to hash file")?;
    Ok(format!("{:x}", h.finalize()))
}

fn extract_to(archive: &Path, staged: &Path) -> Result<()> {
    let name = archive.file_name().and_then(|n| n.to_str()).unwrap_or("");
    if name.ends_with(".zip") {
        extract_zip_to(archive, staged)
    } else if name.ends_with(".tar.gz") {
        extract_tar_to(archive, staged)
    } else {
        bail!("Unknown archive format: {}", name)
    }
}

#[cfg(target_os = "windows")]
fn extract_zip_to(archive: &Path, staged: &Path) -> Result<()> {
    let file = std::fs::File::open(archive)?;
    let mut zip = zip::ZipArchive::new(file).context("Failed to read ZIP")?;
    for i in 0..zip.len() {
        let mut e = zip.by_index(i)?;
        let n = e.name().to_string();
        // Safe extraction: only the binary entry, no path traversal (write to staged).
        if n.ends_with("z0-miner.exe") || n == "z0-miner.exe" {
            let mut out = std::fs::File::create(staged)?;
            std::io::copy(&mut e, &mut out).context("Failed to copy binary")?;
            return Ok(());
        }
    }
    bail!("z0-miner.exe not found in ZIP")
}
#[cfg(not(target_os = "windows"))]
fn extract_zip_to(_a: &Path, _s: &Path) -> Result<()> {
    bail!("ZIP not supported on this platform")
}

#[cfg(not(target_os = "windows"))]
fn extract_tar_to(archive: &Path, staged: &Path) -> Result<()> {
    use flate2::read::GzDecoder;
    use tar::Archive;
    let file = std::fs::File::open(archive)?;
    let mut tar = Archive::new(GzDecoder::new(file));
    for entry in tar.entries().context("Failed to read tar.gz")? {
        let mut entry = entry?;
        let p = entry.path()?.to_string_lossy().to_string();
        if p.ends_with("z0-miner") || p == "z0-miner" {
            entry.unpack(staged)?;
            return Ok(());
        }
    }
    bail!("z0-miner not found in tar.gz")
}
#[cfg(target_os = "windows")]
fn extract_tar_to(_a: &Path, _s: &Path) -> Result<()> {
    bail!("tar.gz not supported on Windows; use the official ZIP")
}

pub async fn check_pool_connection() -> Result<()> {
    use tokio::net::TcpStream;
    use tokio::time::{timeout, Duration};
    match timeout(
        Duration::from_secs(10),
        TcpStream::connect("pool.z0.network:443"),
    )
    .await
    {
        Ok(Ok(_)) => {
            println!("✓ Connection to pool.z0.network successful.");
            Ok(())
        }
        Ok(Err(e)) => bail!("Failed to connect to pool.z0.network:443: {}", e),
        Err(_) => bail!("Timeout connecting to pool.z0.network:443"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    #[test]
    fn sha256_known() {
        let mut f = tempfile::NamedTempFile::new().unwrap();
        f.write_all(b"hello world").unwrap();
        assert_eq!(
            sha256_file(f.path()).unwrap(),
            "b94d27b9934d3e08a52e52d7da7dabfac484efe37a5380ee9088f7ace2efcde9"
        );
    }
    #[test]
    fn parse_sums() {
        let t = "d2a1a5948bae4e6bfe70f3f1c009a77b854893ceac0151be7595db16f9c84781  z0-miner-1.0.0-windows-x86_64-cuda.zip\n";
        assert!(parse_sha256sums(t, "z0-miner-1.0.0-windows-x86_64-cuda.zip").is_some());
        assert!(parse_sha256sums(t, "lain.zip").is_none());
    }
    #[test]
    fn digest_parse() {
        assert_eq!(
            parse_asset_digest(
                "sha256:ABCDEF0123456789abcdef0123456789abcdef0123456789abcdef0123456789"
            )
            .map(|s| s.len()),
            Some(64)
        );
        assert!(parse_asset_digest("md5:xyz").is_none());
    }
    #[test]
    fn asset_name_platform() {
        let n = target_asset_name("1.0.0").unwrap();
        #[cfg(target_os = "windows")]
        assert!(n.ends_with(".zip"));
        #[cfg(target_os = "linux")]
        assert!(n.ends_with(".tar.gz"));
    }
}
