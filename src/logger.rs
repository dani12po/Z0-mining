use anyhow::Result;
use chrono::Local;
use std::path::PathBuf;
use tokio::fs::OpenOptions;
use tokio::io::AsyncWriteExt;
use tokio::sync::Mutex;
use tracing::warn;

/// Maximum log file size before rotation (10 MB)
const MAX_LOG_BYTES: u64 = 10 * 1024 * 1024;
/// Number of old log files to keep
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
            // worker id is public on the pool; still show only prefix to reduce noise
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

    /// Ensure the log directory exists.
    pub async fn init(&self) -> Result<()> {
        if let Some(parent) = self.path.parent() {
            tokio::fs::create_dir_all(parent).await?;
        }
        // Read the size of the existing log file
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

    /// Write one line with a single-writer lock (rotation+append atomic against other writers),
    /// and redact long payout addresses so they do not leak into debug logs.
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
            warn!("Failed to write log: {}", e);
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
        // Rename active log → .1
        let backup = numbered_path(&self.path, 1);
        let _ = tokio::fs::rename(&self.path, &backup).await;
    }

    /// Read the last N lines from the active log.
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

        logger.write("line one").await;
        logger.write("line two").await;
        logger.write("line three").await;

        let lines = logger.tail(2).await;
        assert_eq!(lines.len(), 2);
        assert!(lines[0].contains("line two"));
        assert!(lines[1].contains("line three"));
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
