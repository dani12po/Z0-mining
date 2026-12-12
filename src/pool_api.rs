//! Read-only Official Pool API client (https://pool.z0.network/docs).
//! Skema field ditoleransi terhadap field tambahan & nama alternatif.
//! UNVERIFIED: respons live pool mengembalikan HTTP 403 dari lingkungan audit
//! (2026-12-12); parser ditulis toleran dan kegagalan ditampilkan apa adanya.
use anyhow::{bail, Context, Result};
use serde_json::Value;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::Mutex;

pub const POOL_BASE: &str = "https://pool.z0.network";

#[derive(Debug, Clone, Default)]
#[allow(dead_code)]
pub struct MinerSnapshot {
    pub worker_id: String,
    pub hashrate: Option<String>,
    pub shares_accepted: Option<u64>,
    pub shares_rejected: Option<u64>,
    pub immature: Option<String>,
    pub payable: Option<String>,
    pub in_flight: Option<String>,
    pub paid: Option<String>,
    pub blocks_contributed: Option<u64>,
    pub rig: Option<String>,
    pub raw: Option<Value>,
}

#[allow(dead_code)]
pub struct PoolApi {
    client: reqwest::Client,
    base: String,
}

#[allow(dead_code)]
impl PoolApi {
    pub fn new(client: reqwest::Client) -> Self {
        Self {
            client,
            base: POOL_BASE.to_string(),
        }
    }
    pub fn with_base(client: reqwest::Client, base: String) -> Self {
        Self { client, base }
    }

    pub async fn get_json(&self, path: &str) -> Result<Value> {
        let url = format!("{}{}", self.base.trim_end_matches('/'), path);
        let resp = self
            .client
            .get(&url)
            .timeout(Duration::from_secs(15))
            .send()
            .await
            .with_context(|| format!("Pool API tidak terjangkau: {}", path))?;
        let status = resp.status();
        if status.as_u16() == 429 {
            let retry = resp
                .headers()
                .get("retry-after")
                .and_then(|v| v.to_str().ok())
                .unwrap_or("30");
            bail!(
                "Pool API rate-limited (429) path={} retry-after={}s",
                path,
                retry
            );
        }
        if !status.is_success() {
            bail!("Pool API HTTP {} path={}", status.as_u16(), path);
        }
        let text = resp.text().await?;
        serde_json::from_str(&text).with_context(|| format!("JSON pool tidak valid path={}", path))
    }

    pub async fn health(&self) -> Result<Value> {
        self.get_json("/api/health").await
    }
    pub async fn config(&self) -> Result<Value> {
        self.get_json("/api/config").await
    }
    pub async fn stats(&self) -> Result<Value> {
        self.get_json("/api/stats").await
    }
    pub async fn history(&self, hours: u32) -> Result<Value> {
        self.get_json(&format!("/api/history?hours={}", hours))
            .await
    }
    pub async fn blocks(&self) -> Result<Value> {
        self.get_json("/api/blocks").await
    }
    pub async fn payouts(&self) -> Result<Value> {
        self.get_json("/api/payouts").await
    }
    pub async fn anchors(&self) -> Result<Value> {
        self.get_json("/api/anchors").await
    }

    pub async fn miner(&self, worker_id: &str) -> Result<MinerSnapshot> {
        let v = self.get_json(&format!("/api/miner/{}", worker_id)).await?;
        Ok(parse_miner(worker_id, &v))
    }
}

fn find<'a>(v: &'a Value, keys: &[&str]) -> Option<&'a Value> {
    if let Some(o) = v.as_object() {
        for k in keys {
            if let Some(x) = o.get(*k) {
                return Some(x);
            }
        }
        for x in o.values() {
            if let Some(r) = find(x, keys) {
                return Some(r);
            }
        }
    }
    if let Some(a) = v.as_array() {
        for x in a {
            if let Some(r) = find(x, keys) {
                return Some(r);
            }
        }
    }
    None
}
fn get_str(v: &Value, keys: &[&str]) -> Option<String> {
    find(v, keys).and_then(|x| {
        x.as_str()
            .map(|s| s.to_string())
            .or_else(|| x.as_f64().map(|n| n.to_string()))
    })
}
fn get_u64(v: &Value, keys: &[&str]) -> Option<u64> {
    find(v, keys).and_then(|x| {
        x.as_u64()
            .or_else(|| x.as_f64().map(|n| n as u64))
            .or_else(|| x.as_str().and_then(|s| s.parse().ok()))
    })
}

pub fn parse_miner(worker_id: &str, v: &Value) -> MinerSnapshot {
    MinerSnapshot {
        worker_id: worker_id.to_string(),
        hashrate: get_str(v, &["hashrate", "accepted_hashrate", "hash_rate"]),
        shares_accepted: get_u64(
            v,
            &["shares_accepted", "accepted_shares", "ok", "shares_ok"],
        ),
        shares_rejected: get_u64(
            v,
            &["shares_rejected", "rejected_shares", "bad", "shares_bad"],
        ),
        immature: get_str(v, &["immature", "immature_balance", "balance_immature"]),
        payable: get_str(v, &["payable", "payable_balance", "balance_payable"]),
        in_flight: get_str(v, &["in_flight", "inflight", "pending_payout"]),
        paid: get_str(v, &["paid", "paid_total", "total_paid"]),
        blocks_contributed: get_u64(v, &["blocks_contributed", "block_contributions", "blocks"]),
        rig: get_str(v, &["rig", "worker_name"]),
        raw: Some(v.clone()),
    }
}

/// Task polling konservatif (default 30 dtk). Worker ID dibaca dari stats miner.
pub async fn poll_loop(
    api: Arc<PoolApi>,
    worker: Arc<Mutex<Option<String>>>,
    snapshot: Arc<Mutex<Option<MinerSnapshot>>>,
    shutdown: Arc<std::sync::atomic::AtomicBool>,
    interval_secs: u64,
) {
    use std::sync::atomic::Ordering;
    loop {
        if shutdown.load(Ordering::Relaxed) {
            return;
        }
        let wid = worker.lock().await.clone();
        if let Some(w) = wid {
            match api.miner(&w).await {
                Ok(s) => {
                    *snapshot.lock().await = Some(s);
                }
                Err(e) => tracing::warn!("Pool API miner error (worker {}): {}", w, e),
            }
        }
        let mut waited = 0u64;
        while waited < interval_secs.max(10) {
            if shutdown.load(Ordering::Relaxed) {
                return;
            }
            tokio::time::sleep(Duration::from_secs(1)).await;
            waited += 1;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn parse_tolerant_fixture() {
        let v: Value = serde_json::json!({"worker_id":"z0wabc","hashrate":259480,"shares_accepted":602,"bad":0,"immature":"12.5","payable":"0","blocks_contributed":1,"unknown_extra":true});
        let s = parse_miner("z0wabc", &v);
        assert_eq!(s.shares_accepted, Some(602));
        assert_eq!(s.immature.as_deref(), Some("12.5"));
        assert_eq!(s.blocks_contributed, Some(1));
    }
    #[test]
    fn parse_malformed_fields_missing() {
        let v: Value = serde_json::json!({});
        let s = parse_miner("x", &v);
        assert!(s.shares_accepted.is_none() && s.immature.is_none());
    }
}
