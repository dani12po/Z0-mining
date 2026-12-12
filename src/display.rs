use std::time::{Duration, Instant};

/// Statistics from the official z0-miner output.
/// Shares/blocks counters from the miner are CUMULATIVE: store the last value,
/// do not accumulate per status line.
#[derive(Debug, Default, Clone)]
pub struct MinerStats {
    pub hashrate: Option<String>,
    pub hashrate_avg: Option<String>,
    pub uptime_seconds: Option<u64>,
    pub shares_sent: u64,
    pub shares_accepted: u64,
    pub shares_rejected: u64,
    pub quantus_blocks: u64,
    pub z0_blocks: u64,
    pub network: Option<String>,
    pub pool_info: Option<String>,
    pub lane: Option<String>,
    pub engine: Option<String>,
    pub gpu: Option<String>,
    pub backend: Option<String>,
    pub worker_id: Option<String>,
    pub worker_full: Option<String>,
    pub payout_address: Option<String>,
    pub pool_connected: bool,
    pub engine_initialized: bool,
    pub last_share_seconds_ago: Option<u64>,
    pub last_line: String,
    pub start_time: Option<Instant>,
}

#[allow(dead_code)]
#[derive(Debug)]
pub enum DisplayEvent {
    Line(String),
    Restarting { attempt: u32, delay_secs: u64 },
    Stopped,
}

const UNITS: [&str; 5] = ["GH/s", "MH/s", "KH/s", "kH/s", "H/s"];

impl MinerStats {
    pub fn new() -> Self {
        MinerStats {
            start_time: Some(Instant::now()),
            ..Default::default()
        }
    }

    pub fn acceptance_rate(&self) -> Option<f64> {
        let done = self.shares_accepted + self.shares_rejected;
        if done == 0 {
            None
        } else {
            Some(100.0 * self.shares_accepted as f64 / done as f64)
        }
    }

    pub fn update(&mut self, line: &str) {
        self.last_line = line.to_string();
        let lower = line.to_lowercase();

        // --- Periodic official status line ---
        // "288.19 KH/s (avg 259.48 KH/s, up 4463s) | shares sent 602 ok 602 bad 0 | quantus blocks 0 | z0 blocks 0"
        if let Some(hr) = parse_first_hashrate(line) {
            self.hashrate = Some(hr);
        }
        if let Some(avg) = parse_after(line, "(avg ") {
            if let Some(v) = parse_hashrate_at(line, line.find("(avg ").unwrap_or(0) + 5) {
                self.hashrate_avg = Some(v);
            }
            let _ = avg;
        }
        if let Some(up) = parse_int_after(line, "up ") {
            if line.contains("avg") {
                self.uptime_seconds = Some(up);
            }
        }
        if let Some(sent) = parse_int_after(line, "shares sent ") {
            self.shares_sent = sent;
        }
        if let Some(ok) = parse_int_after(line, " ok ") {
            self.shares_accepted = ok;
        }
        if let Some(bad) = parse_int_after(line, " bad ") {
            self.shares_rejected = bad;
        }
        if let Some(q) = parse_int_after(line, "quantus blocks ") {
            self.quantus_blocks = q;
        }
        if let Some(z) = parse_int_after(line, "z0 blocks ") {
            self.z0_blocks = z;
        }

        // --- Registration line: network ..., pool ..., lane ..., worker ..., payout address ... ---
        if lower.contains("payout address") {
            if let Some(rest) = line.split("payout address").nth(1) {
                if let Some(tok) = rest.split_whitespace().find(|t| t.starts_with("z01")) {
                    self.payout_address =
                        Some(tok.trim_matches(|c: char| !c.is_alphanumeric()).to_string());
                }
            }
            if let Some(w) = parse_worker_token(line) {
                self.set_worker(&w);
            }
            if let Some(pool) = word_after(line, "pool ") {
                self.pool_info = Some(pool.trim_end_matches(',').to_string());
            }
            if let Some(l) = word_after(line, "lane ") {
                self.lane = Some(l.trim_end_matches(',').to_string());
            }
            if let Some(n) = word_after(line, "network ") {
                self.network = Some(n.trim_end_matches(',').to_string());
            }
        }

        // "(registered as worker z0w...)" / "connecting to pool IP:7777 as z0w....RIG"
        if lower.contains("registered as worker") {
            if let Some(w) = word_after(line, "registered as worker ") {
                self.set_worker(w.trim_end_matches(')'));
            }
        }
        if lower.contains("connecting to pool") {
            self.pool_connected = true;
            if let Some(p) = word_after(line, "connecting to pool ") {
                self.lane = Some(p.to_string());
            }
            if let Some(w) = word_after(line, " as ") {
                self.set_worker(w);
            }
        }
        if lower.contains("worker:") || lower.contains("worker id") {
            self.set_worker(extract_after_colon(line).trim());
        }
        if lower.contains("pool:") || lower.starts_with("pool ") {
            self.pool_info = Some(line.to_string());
        }

        // --- Engine: "engine wgpu: Intel(R) Iris(R) Plus Graphics (Vulkan) (batch ...)" ---
        if let Some(rest) = line.split("engine ").nth(1) {
            if line.contains("engine wgpu")
                || line.contains("engine cuda")
                || line.contains("engine cpu")
                || rest.contains(':')
            {
                let (eng, after) = match rest.split_once(':') {
                    Some((a, b)) => (a.trim(), b.trim()),
                    None => (rest.trim(), ""),
                };
                if !eng.is_empty() && eng.split_whitespace().count() == 1 {
                    self.engine = Some(eng.to_lowercase());
                    self.engine_initialized = true;
                    if !after.is_empty() {
                        self.gpu =
                            Some(after.split(" (").next().unwrap_or(after).trim().to_string());
                        if after.contains("Vulkan") {
                            self.backend = Some("Vulkan".into());
                        }
                        if after.contains("CUDA") {
                            self.backend = Some("CUDA".into());
                        }
                    }
                }
            }
        }
        if lower.contains("cuda not usable") || lower.contains("vulkan") && lower.contains("not") {
            // engine fallback is still recorded via the next engine line; don't claim a fake GPU
        }

        // Fallback non-cumulative share events (only if the cumulative format has never been seen)
        if self.shares_sent == 0 && self.shares_accepted == 0 && self.shares_rejected == 0 {
            if lower.contains("accepted")
                && !lower.contains("not accepted")
                && !lower.contains("shares sent")
            {
                self.shares_accepted += 1;
            }
            if (lower.contains("rejected") || lower.contains("stale"))
                && !lower.contains("shares sent")
            {
                self.shares_rejected += 1;
            }
        }
        if lower.contains("accepted") || lower.contains("ok ") {
            self.last_share_seconds_ago = Some(0);
        }

        if (self.payout_address.is_none())
            && (lower.contains("payout") || lower.contains("address:"))
        {
            if let Some(a) = extract_z0_address(line) {
                self.payout_address = Some(a);
            }
        }
    }

    fn set_worker(&mut self, w: &str) {
        let w = w
            .trim()
            .trim_matches(|c: char| c == ',' || c == ';' || c == ')');
        if w.is_empty() {
            return;
        }
        let stem = w.split('.').next().unwrap_or(w).trim().to_string();
        if w.contains('.') || self.worker_full.is_none() {
            self.worker_full = Some(w.to_string());
        }
        self.worker_id = Some(stem);
    }

    pub fn render_summary(&self) -> String {
        let up = self
            .uptime_seconds
            .map(|s| format_duration(Duration::from_secs(s)))
            .unwrap_or_else(|| {
                self.start_time
                    .map(|t| format_duration(t.elapsed()))
                    .unwrap_or_else(|| "?".into())
            });
        let hr = self.hashrate.as_deref().unwrap_or("--");
        let avg = self.hashrate_avg.as_deref().unwrap_or("--");
        let rate = self
            .acceptance_rate()
            .map(|r| format!("{:.1}%", r))
            .unwrap_or_else(|| "-".into());
        format!(
            "{} (avg {}) | sent {} ok {} bad {} ({}) | quantus {} z0 {} | up {}",
            hr,
            avg,
            self.shares_sent,
            self.shares_accepted,
            self.shares_rejected,
            rate,
            self.quantus_blocks,
            self.z0_blocks,
            up
        )
    }

    pub fn render_dashboard(
        &self,
        pid: Option<u32>,
        restart_count: u32,
        pool: Option<&crate::pool_api::MinerSnapshot>,
    ) -> String {
        let mut s = String::new();
        s.push_str("Z0-MINE — OFFICIAL QPoW MANAGER\n\n");
        s.push_str("NETWORK\n");
        s.push_str(&format!(
            "  Network : {}\n  Algorithm: QPoW\n  Pool    : {}\n  Lane    : {}\n  Status  : {}\n",
            self.network.as_deref().unwrap_or("z0-main"),
            self.pool_info
                .as_deref()
                .unwrap_or("https://pool.z0.network"),
            self.lane.as_deref().unwrap_or("-"),
            if self.pool_connected {
                "CONNECTED"
            } else {
                "unknown"
            }
        ));
        s.push_str("\nWALLET\n");
        s.push_str(&format!(
            "  Payout  : {}\n  Worker ID: {}\n",
            self.payout_address
                .as_deref()
                .map(mask_addr)
                .unwrap_or("-".into())
                .as_str(),
            self.worker_id.as_deref().unwrap_or("-")
        ));
        s.push_str("\nMINING ENGINE\n");
        s.push_str(&format!(
            "  Engine: {}\n  GPU   : {}\n  Backend: {}\n",
            self.engine.as_deref().unwrap_or("-"),
            self.gpu.as_deref().unwrap_or("-"),
            self.backend.as_deref().unwrap_or("-")
        ));
        s.push_str("\nPERFORMANCE\n");
        s.push_str(&format!(
            "  Current : {}\n  Average : {}\n  Uptime  : {}\n",
            self.hashrate.as_deref().unwrap_or("-"),
            self.hashrate_avg.as_deref().unwrap_or("-"),
            self.uptime_seconds
                .map(|v| format_duration(Duration::from_secs(v)))
                .unwrap_or_else(|| "-".into())
        ));
        s.push_str("\nSHARES\n");
        s.push_str(&format!(
            "  Submitted: {}\n  Accepted : {}\n  Rejected : {}\n  Acceptance: {}\n",
            self.shares_sent,
            self.shares_accepted,
            self.shares_rejected,
            self.acceptance_rate()
                .map(|r| format!("{:.1}%", r))
                .unwrap_or_else(|| "-".into())
        ));
        s.push_str(&format!(
            "\nBLOCKS\n  Quantus Blocks: {}\n  Z0 Blocks     : {}\n",
            self.quantus_blocks, self.z0_blocks
        ));
        s.push_str("\nPOOL REWARDS (API)\n");
        match pool {
            Some(p) => s.push_str(&format!(
                "  Immature: {}\n  Payable : {}\n  InFlight: {}\n  Paid    : {}\n",
                p.immature.as_deref().unwrap_or("-"),
                p.payable.as_deref().unwrap_or("-"),
                p.in_flight.as_deref().unwrap_or("-"),
                p.paid.as_deref().unwrap_or("-")
            )),
            None => s.push_str("  (not yet available)\n"),
        }
        s.push_str(&format!(
            "\nSYSTEM\n  Miner PID: {}\n  Watchdog: {}\n  Restart Count: {}\n",
            pid.map(|p| p.to_string()).unwrap_or_else(|| "-".into()),
            if self.pool_connected {
                "HEALTHY"
            } else {
                "UNKNOWN"
            },
            restart_count
        ));
        s
    }

    pub fn render_header(&self) -> String {
        let mut lines = vec![
            "┌─────────────────────────────────────────────────┐".to_string(),
            "│           z0-mine — QPoW Mining Manager         │".to_string(),
            "└─────────────────────────────────────────────────┘".to_string(),
        ];
        if let Some(p) = &self.pool_info {
            lines.push(format!("Pool  : {}", p));
        }
        if let Some(w) = &self.worker_id {
            lines.push(format!("Worker: {}", w));
        }
        if let Some(a) = &self.payout_address {
            lines.push(format!("Payout: {}", mask_addr(a)));
        }
        lines.join("\n")
    }
}

fn mask_addr(a: &str) -> String {
    if a.len() > 16 {
        format!("{}…{}", &a[..8], &a[a.len() - 4..])
    } else {
        a.to_string()
    }
}

pub fn format_duration(d: Duration) -> String {
    let t = d.as_secs();
    let (h, m, s) = (t / 3600, (t % 3600) / 60, t % 60);
    if h > 0 {
        format!("{}h {:02}m {:02}s", h, m, s)
    } else if m > 0 {
        format!("{}m {:02}s", m, s)
    } else {
        format!("{}s", s)
    }
}

fn word_after<'a>(line: &'a str, key: &str) -> Option<&'a str> {
    line.split(key)
        .nth(1)
        .and_then(|r| r.split_whitespace().next())
}
fn parse_after<'a>(line: &'a str, key: &str) -> Option<&'a str> {
    line.split(key).nth(1)
}
fn parse_int_after(line: &str, key: &str) -> Option<u64> {
    let rest = line.split(key).nth(1)?;
    rest.split(|c: char| !c.is_ascii_digit())
        .next()?
        .parse()
        .ok()
}
fn parse_first_hashrate(line: &str) -> Option<String> {
    parse_hashrate_at(line, 0)
}
fn parse_hashrate_at(line: &str, from: usize) -> Option<String> {
    let hay = &line[from.min(line.len())..];
    for unit in UNITS {
        if let Some(pos) = hay.find(unit) {
            let before = &hay[..pos];
            if let Some(tok) = before.split_whitespace().last() {
                let tok = tok.trim_matches(|c: char| !(c.is_ascii_digit() || c == '.'));
                if tok.parse::<f64>().is_ok() {
                    return Some(format!("{} {}", tok, unit));
                }
            }
        }
    }
    None
}
#[allow(dead_code)]
fn parse_hashrate(line: &str) -> Option<String> {
    parse_first_hashrate(line)
}
fn extract_after_colon(line: &str) -> String {
    line.splitn(2, ':').nth(1).unwrap_or("").trim().to_string()
}
fn parse_worker_token(line: &str) -> Option<String> {
    for tok in line.split(|c: char| c.is_whitespace() || c == ',' || c == ';') {
        if tok.starts_with("z0w") {
            return Some(tok.to_string());
        }
    }
    None
}
fn extract_z0_address(line: &str) -> Option<String> {
    for tok in line.split_whitespace() {
        let clean = tok.trim_matches(|c: char| !c.is_alphanumeric());
        if clean.starts_with("z01") && clean.len() >= 10 {
            return Some(clean.to_string());
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    const FIXTURE: &str = "288.19 KH/s (avg 259.48 KH/s, up 4463s) | shares sent 602 ok 602 bad 0 | quantus blocks 0 | z0 blocks 0";
    const REGISTRATION: &str = "network z0-main, pool https://pool.z0.network, lane mine.z0.network:7777, worker z0wzkemvyv1nkz3.DANIXYZ; payout address z01abcdefghijklmnopqrstuvwxyz0123456789 (registered as worker z0wzkemvyv1nkz3)";
    #[test]
    fn fixture_khs_cumulative() {
        let mut s = MinerStats::new();
        s.update(FIXTURE);
        s.update(FIXTURE);
        assert_eq!(s.hashrate.as_deref(), Some("288.19 KH/s"));
        assert_eq!(s.hashrate_avg.as_deref(), Some("259.48 KH/s"));
        assert_eq!(s.uptime_seconds, Some(4463));
        assert_eq!(
            (s.shares_sent, s.shares_accepted, s.shares_rejected),
            (602, 602, 0)
        );
        assert_eq!(s.acceptance_rate(), Some(100.0));
    }
    #[test]
    fn units() {
        assert_eq!(parse_hashrate("10.5 H/s"), Some("10.5 H/s".into()));
        assert_eq!(parse_hashrate("142.3 MH/s"), Some("142.3 MH/s".into()));
        assert_eq!(parse_hashrate("2.1 GH/s"), Some("2.1 GH/s".into()));
        assert_eq!(parse_hashrate("45 kH/s"), Some("45 kH/s".into()));
        assert!(parse_hashrate("connecting").is_none());
    }
    #[test]
    fn registration_line() {
        let mut s = MinerStats::new();
        s.update(REGISTRATION);
        assert_eq!(s.worker_id.as_deref(), Some("z0wzkemvyv1nkz3"));
        assert_eq!(s.worker_full.as_deref(), Some("z0wzkemvyv1nkz3.DANIXYZ"));
        assert_eq!(s.network.as_deref(), Some("z0-main"));
        assert!(s
            .lane
            .as_deref()
            .unwrap_or("")
            .contains("mine.z0.network:7777"));
        assert!(s.payout_address.as_deref().unwrap_or("").starts_with("z01"));
    }
    #[test]
    fn engine_and_connecting() {
        let mut s = MinerStats::new();
        s.update("engine wgpu: Intel(R) Iris(R) Plus Graphics (Vulkan) (batch 4194304 nonces)");
        assert_eq!(s.engine.as_deref(), Some("wgpu"));
        assert!(s.gpu.as_deref().unwrap_or("").contains("Intel"));
        assert_eq!(s.backend.as_deref(), Some("Vulkan"));
        s.update("connecting to pool 144.91.105.63:7777 as z0wzkemvyv1nkz3.DANIXYZ");
        assert!(s.pool_connected);
        assert_eq!(s.worker_id.as_deref(), Some("z0wzkemvyv1nkz3"));
    }
    #[test]
    fn blocks_and_bad() {
        let mut s = MinerStats::new();
        s.update("1.0 MH/s (avg 1.0 MH/s, up 60s) | shares sent 10 ok 8 bad 2 | quantus blocks 3 | z0 blocks 5");
        assert_eq!(
            (s.quantus_blocks, s.z0_blocks, s.shares_rejected),
            (3, 5, 2)
        );
    }
    #[test]
    fn duration_fmt() {
        assert_eq!(format_duration(Duration::from_secs(3661)), "1h 01m 01s");
    }
    #[test]
    fn summary_contains_cumulative() {
        let mut s = MinerStats::new();
        s.update(FIXTURE);
        let sum = s.render_summary();
        assert!(sum.contains("602") && sum.contains("259.48 KH/s"));
    }
}
