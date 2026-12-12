use anyhow::Result;
use chrono::Local;
use std::path::PathBuf;
use tokio::fs::OpenOptions;
use tokio::io::AsyncWriteExt;
use tokio::sync::Mutex;
use tracing::warn;

/// Ukuran file log maksimal sebelum dirotasi (10 MB)
const MAX_LOG_BYTES: u64 = 10 * 1024 * 1024;
/// Jumlah file log lama yang disimpan
const MAX_LOG_FILES: u32 = 5;

pub struct Logger {
    path: PathBuf,
    inner: Mutex<LoggerInner>,
    max_bytes: u64,
    max_files: u32,
}

pub fn redact(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    for tok in line.split_inclusive(char::is_whitespace) {
        let trimmed = tok.trim_end_matches(|c: char| !c.is_alphanumeric());
        let suffix_len = tok.len() - trimmed.len();
        if trimmed.starts_with("z01") && trimmed.len() > 20 {
            out.push_str(&format!(
                "{}…{}",
                &trimmed[..8],
                &trimmed[trimmed.len() - 4..]
            ));
        } else if trimmed.starts_with("z0w") && trimmed.len() > 20 {
            // worker id publik di pool, tetap tampilkan hanya prefix agar tidak noise
            out.push_str(trimmed);
        } else {
            out.push_str(trimmed);
        }
        if suffix_len > 0 {
            out.push_str(&tok[trimmed.len()..]);
        }
    }
    out
}

struct LoggerInner {
    written: u64,
}

impl Logger {
    pub fn new(path: &str) -> Self {
        Logger {
            path: PathBuf::from(path),
            inner: Mutex::new(LoggerInner { written: 0 }),
            max_bytes: MAX_LOG_BYTES,
            max_files: MAX_LOG_FILES,
        }
    }

    /// Pastikan direktori log ada.
    pub async fn init(&self) -> Result<()> {
        if let Some(parent) = self.path.parent() {
            tokio::fs::create_dir_all(parent).await?;
        }
        // Baca ukuran file log yang ada
        let size = tokio::fs::metadata(&self.path)
            .await
            .map(|m| m.len())
            .unwrap_or(0);
        self.inner.lock().await.written = size;
        Ok(())
    }

    pub fn with_limits(path: &str, max_mb: u64, max_files: u32) -> Self {
        Logger {
            path: PathBuf::from(path),
            inner: Mutex::new(LoggerInner { written: 0 }),
            max_bytes: max_mb.max(1) * 1024 * 1024,
            max_files: max_files.max(1),
        }
    }

    /// Tulis satu baris dengan single-writer lock (rotasi+append atomik terhadap writer lain),
    /// dan redaksi payout address panjang agar tidak bocor ke log debug.
    pub async fn write(&self, line: &str) {
        let timestamp = Local::now().format("%Y-%m-%d %H:%M:%S");
        let entry = format!("[{}] {}\n", timestamp, redact(line));
        let bytes = entry.len() as u64;
        let mut inner = self.inner.lock().await;
        if inner.written + bytes > self.max_bytes {
            self.rotate_inner().await;
            inner.written = 0;
        }
        if let Err(e) = self.append(&entry).await {
            warn!("Gagal menulis log: {}", e);
        } else {
            inner.written += bytes;
        }
    }

    async fn append(&self, entry: &str) -> Result<()> {
        let mut file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.path)
            .await?;
        file.write_all(entry.as_bytes()).await?;
        Ok(())
    }

    async fn rotate_inner(&self) {
        for i in (1..self.max_files).rev() {
            let from = numbered_path(&self.path, i);
            let to = numbered_path(&self.path, i + 1);
            if from.exists() {
                let _ = tokio::fs::rename(&from, &to).await;
            }
        }
        // Rename log aktif → .1
        let backup = numbered_path(&self.path, 1);
        let _ = tokio::fs::rename(&self.path, &backup).await;
    }

    /// Baca N baris terakhir dari log aktif.
    pub async fn tail(&self, n: usize) -> Vec<String> {
        match tokio::fs::read_to_string(&self.path).await {
            Ok(content) => content
                .lines()
                .rev()
                .take(n)
                .map(|l| l.to_string())
                .collect::<Vec<_>>()
                .into_iter()
                .rev()
                .collect(),
            Err(_) => Vec::new(),
        }
    }
}

fn numbered_path(base: &PathBuf, n: u32) -> PathBuf {
    let stem = base.file_stem().and_then(|s| s.to_str()).unwrap_or("miner");
    let ext = base.extension().and_then(|s| s.to_str()).unwrap_or("log");
    let parent = base.parent().unwrap_or(std::path::Path::new("."));
    parent.join(format!("{}.{}.{}", stem, n, ext))
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[tokio::test]
    async fn write_and_tail() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("test.log").to_str().unwrap().to_string();
        let logger = Logger::new(&path);
        logger.init().await.unwrap();

        logger.write("baris satu").await;
        logger.write("baris dua").await;
        logger.write("baris tiga").await;

        let lines = logger.tail(2).await;
        assert_eq!(lines.len(), 2);
        assert!(lines[0].contains("baris dua"));
        assert!(lines[1].contains("baris tiga"));
    }

    #[tokio::test]
    async fn init_creates_dir() {
        let dir = tempdir().unwrap();
        let path = dir
            .path()
            .join("sublogs")
            .join("miner.log")
            .to_str()
            .unwrap()
            .to_string();
        let logger = Logger::new(&path);
        assert!(logger.init().await.is_ok());
    }
}
