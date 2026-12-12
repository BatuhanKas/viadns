use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use anyhow::{anyhow, Result};
use reqwest::header::{ACCEPT, CONTENT_TYPE};
use reqwest::Client;
use tracing::{debug, warn};

const DNS_MESSAGE_MIME: &str = "application/dns-message";

struct UpstreamState {
    url: String,
    ewma_latency_us: AtomicU64,
    consecutive_failures: AtomicUsize,
}

pub struct DohPool {
    client: Client,
    upstreams: Vec<UpstreamState>,
}

impl DohPool {
    pub fn new(urls: Vec<String>, timeout: Duration) -> Result<Self> {
        if urls.is_empty() {
            return Err(anyhow!("at least one DoH upstream URL is required"));
        }

        let client = Client::builder()
            .use_rustls_tls()
            .timeout(timeout)
            .connect_timeout(timeout)
            .tcp_nodelay(true)
            .pool_idle_timeout(Duration::from_secs(90))
            .pool_max_idle_per_host(8)
            .build()?;

        let upstreams = urls
            .into_iter()
            .map(|url| UpstreamState {
                url,
                // Optimistic initial latency so every endpoint gets tried early.
                ewma_latency_us: AtomicU64::new(50_000),
                consecutive_failures: AtomicUsize::new(0),
            })
            .collect();

        Ok(Self { client, upstreams })
    }

    /// Resolve raw DNS wire query using the healthiest, lowest-latency upstream first.
    pub async fn resolve(&self, wire_query: &[u8]) -> Result<(Vec<u8>, &str, Duration)> {
        let mut order: Vec<usize> = (0..self.upstreams.len()).collect();
        order.sort_by_key(|&i| {
            let u = &self.upstreams[i];
            let fails = u.consecutive_failures.load(Ordering::Relaxed) as u64;
            let lat = u.ewma_latency_us.load(Ordering::Relaxed);
            // Penalize failing upstreams heavily while still allowing recovery.
            (fails.min(5), lat)
        });

        let mut last_err = None;
        for idx in order {
            let upstream = &self.upstreams[idx];
            let start = Instant::now();
            match self.query_single(&upstream.url, wire_query).await {
                Ok(bytes) => {
                    let elapsed = start.elapsed();
                    let sample_us = elapsed.as_micros() as u64;
                    let prev = upstream.ewma_latency_us.load(Ordering::Relaxed);
                    let next = (prev * 3 + sample_us) / 4;
                    upstream.ewma_latency_us.store(next, Ordering::Relaxed);
                    upstream.consecutive_failures.store(0, Ordering::Relaxed);
                    debug!(
                        upstream = %upstream.url,
                        latency_ms = elapsed.as_secs_f64() * 1000.0,
                        "upstream resolved"
                    );
                    return Ok((bytes, &upstream.url, elapsed));
                }
                Err(err) => {
                    upstream
                        .consecutive_failures
                        .fetch_add(1, Ordering::Relaxed);
                    warn!(upstream = %upstream.url, error = %err, "upstream failed, failing over");
                    last_err = Some(err);
                }
            }
        }

        Err(last_err.unwrap_or_else(|| anyhow!("all DoH upstreams failed")))
    }

    async fn query_single(&self, url: &str, wire_query: &[u8]) -> Result<Vec<u8>> {
        let resp = self
            .client
            .post(url)
            .header(CONTENT_TYPE, DNS_MESSAGE_MIME)
            .header(ACCEPT, DNS_MESSAGE_MIME)
            .body(wire_query.to_vec())
            .send()
            .await?;

        let status = resp.status();
        if !status.is_success() {
            return Err(anyhow!("unexpected HTTP status {status}"));
        }

        let body = resp.bytes().await?;
        Ok(body.to_vec())
    }
}
