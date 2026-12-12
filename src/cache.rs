use std::collections::HashMap;
use std::sync::RwLock;
use std::time::{Duration, Instant};

use hickory_proto::op::Message;
use hickory_proto::rr::{DNSClass, Name, RecordType};

#[derive(Debug, Clone, Hash, PartialEq, Eq)]
struct CacheKey {
    name: Name,
    qtype: RecordType,
    qclass: DNSClass,
}

struct CacheEntry {
    raw: Vec<u8>,
    inserted_at: Instant,
    expires_at: Instant,
}

pub struct DnsCache {
    capacity: usize,
    min_ttl: Duration,
    max_ttl: Duration,
    entries: RwLock<HashMap<CacheKey, CacheEntry>>,
}

impl DnsCache {
    pub fn new(capacity: usize, min_ttl: Duration, max_ttl: Duration) -> Self {
        Self {
            capacity,
            min_ttl,
            max_ttl,
            entries: RwLock::new(HashMap::with_capacity(capacity.min(4096))),
        }
    }

    pub fn get(&self, query: &Message) -> Option<Vec<u8>> {
        let key = Self::key_from_message(query)?;
        let now = Instant::now();

        let guard = self.entries.read().ok()?;
        let entry = guard.get(&key)?;
        if now >= entry.expires_at {
            return None;
        }

        let elapsed_secs = now.saturating_duration_since(entry.inserted_at).as_secs() as u32;
        let mut resp = Message::from_vec(&entry.raw).ok()?;
        resp.set_id(query.id());

        for record in resp.answers_mut() {
            record.set_ttl(record.ttl().saturating_sub(elapsed_secs).max(1));
        }
        for record in resp.name_servers_mut() {
            record.set_ttl(record.ttl().saturating_sub(elapsed_secs).max(1));
        }

        resp.to_vec().ok()
    }

    pub fn insert(&self, query: &Message, raw_response: &[u8]) {
        let Some(key) = Self::key_from_message(query) else {
            return;
        };
        let Ok(resp) = Message::from_vec(raw_response) else {
            return;
        };

        // Cache only positive/normal answers or NXDOMAIN with SOA TTL.
        let min_record_ttl = resp
            .answers()
            .iter()
            .chain(resp.name_servers().iter())
            .map(|r| r.ttl())
            .min();

        let Some(ttl_secs) = min_record_ttl else {
            return;
        };

        let ttl = Duration::from_secs(ttl_secs as u64).clamp(self.min_ttl, self.max_ttl);
        let now = Instant::now();

        let Ok(mut guard) = self.entries.write() else {
            return;
        };

        if guard.len() >= self.capacity {
            guard.retain(|_, v| now < v.expires_at);
            if guard.len() >= self.capacity {
                if let Some(evict_key) = guard
                    .iter()
                    .min_by_key(|(_, v)| v.expires_at)
                    .map(|(k, _)| k.clone())
                {
                    guard.remove(&evict_key);
                }
            }
        }

        guard.insert(
            key,
            CacheEntry {
                raw: raw_response.to_vec(),
                inserted_at: now,
                expires_at: now + ttl,
            },
        );
    }

    fn key_from_message(msg: &Message) -> Option<CacheKey> {
        let q = msg.queries().first()?;
        Some(CacheKey {
            name: q.name().clone(),
            qtype: q.query_type(),
            qclass: q.query_class(),
        })
    }
}
