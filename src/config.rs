use std::net::SocketAddr;
use std::time::Duration;

#[derive(Debug, Clone)]
pub struct Config {
    pub listen_addr: SocketAddr,
    pub upstreams: Vec<String>,
    pub timeout: Duration,
    pub cache_capacity: usize,
    pub min_ttl: Duration,
    pub max_ttl: Duration,
}

impl Config {
    /// IP-based DoH endpoints avoid DNS bootstrap poisoning from ISPs.
    pub fn default_upstreams() -> Vec<String> {
        vec![
            "https://1.1.1.1/dns-query".to_string(),
            "https://1.0.0.1/dns-query".to_string(),
            "https://9.9.9.9/dns-query".to_string(),
            "https://8.8.8.8/dns-query".to_string(),
        ]
    }
}
