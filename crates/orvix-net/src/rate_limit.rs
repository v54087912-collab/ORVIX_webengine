//! Per-host request pacing with Retry-After and adaptive backoff.
//! Shared across parallel crawl workers via `Arc`.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use crate::cookies::parse_http_date;

const MAX_HOST_ENTRIES: usize = 4096;
const MAX_BACKOFF_LEVEL: u32 = 6;
const MAX_PENALTY: Duration = Duration::from_secs(120);
const BASE_PENALTY: Duration = Duration::from_millis(500);

/// Thread-safe per-host rate limiter shared across parallel HTTP clients.
#[derive(Debug)]
pub struct RateLimiter {
    min_interval: Duration,
    hosts: Mutex<HashMap<String, HostState>>,
}

#[derive(Debug, Default, Clone)]
struct HostState {
    next_allowed: Option<Instant>,
    penalty_until: Option<Instant>,
    backoff_level: u32,
}

/// Shared rate limiter handle used by parallel crawl workers.
pub type SharedRateLimiter = Arc<RateLimiter>;

impl Default for RateLimiter {
    fn default() -> Self {
        Self::new(0)
    }
}

impl RateLimiter {
    /// Create a limiter enforcing at least `min_interval_ms` between requests to the same host.
    pub fn new(min_interval_ms: u64) -> Self {
        Self {
            min_interval: Duration::from_millis(min_interval_ms),
            hosts: Mutex::new(HashMap::new()),
        }
    }

    pub fn min_interval(&self) -> Duration {
        self.min_interval
    }

    fn lock_hosts(&self) -> std::sync::MutexGuard<'_, HashMap<String, HostState>> {
        self.hosts.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Block until the calling thread may issue a request to `host`.
    /// Reserves the next slot before returning.
    pub fn acquire(&self, host: &str) {
        let key = host.trim().to_ascii_lowercase();
        if key.is_empty() {
            return;
        }
        loop {
            let wait = {
                let mut map = self.lock_hosts();
                let now = Instant::now();
                let state = map.entry(key.clone()).or_default();
                let mut target = state.next_allowed.unwrap_or(now);
                if let Some(pen) = state.penalty_until {
                    if pen > target {
                        target = pen;
                    }
                }
                if target <= now {
                    if self.min_interval.is_zero() {
                        state.penalty_until = None;
                        return;
                    }
                    state.next_allowed = Some(now + self.min_interval);
                    if state.penalty_until.map(|p| p <= now).unwrap_or(false) {
                        state.penalty_until = None;
                    }
                    return;
                }
                target.duration_since(now)
            };
            if wait > Duration::ZERO {
                thread::sleep(wait);
            }
        }
    }

    /// Current delay a request to `host` would need to wait (diagnostics/tests).
    pub fn wait_duration(&self, host: &str) -> Duration {
        let key = host.trim().to_ascii_lowercase();
        let map = self.lock_hosts();
        let Some(state) = map.get(&key) else {
            return Duration::ZERO;
        };
        let now = Instant::now();
        let mut target = state.next_allowed.unwrap_or(now);
        if let Some(pen) = state.penalty_until {
            if pen > target {
                target = pen;
            }
        }
        target.saturating_duration_since(now)
    }

    /// Feed back a response status and optional `Retry-After` header.
    /// 429 / 503 trigger a per-host penalty; successful responses reset backoff.
    pub fn observe_response(&self, host: &str, status: u16, retry_after: Option<&str>) {
        let key = host.trim().to_ascii_lowercase();
        if key.is_empty() {
            return;
        }
        if status == 429 || status == 503 {
            self.penalize(&key, retry_after);
        } else if (200..400).contains(&status) {
            let mut map = self.lock_hosts();
            if let Some(state) = map.get_mut(&key) {
                state.backoff_level = 0;
            }
        }
    }

    fn penalize(&self, host: &str, retry_after: Option<&str>) {
        let mut map = self.lock_hosts();
        if map.len() >= MAX_HOST_ENTRIES && !map.contains_key(host) {
            let now = Instant::now();
            map.retain(|_, st| {
                st.next_allowed.map(|t| t > now).unwrap_or(false)
                    || st.penalty_until.map(|t| t > now).unwrap_or(false)
            });
            if map.len() >= MAX_HOST_ENTRIES {
                map.clear();
            }
        }
        let state = map.entry(host.to_string()).or_default();
        state.backoff_level = (state.backoff_level + 1).min(MAX_BACKOFF_LEVEL);
        let parsed = retry_after.and_then(parse_retry_after);
        let delay = parsed.unwrap_or_else(|| {
            let exp = 1u64 << (state.backoff_level.saturating_sub(1));
            BASE_PENALTY.saturating_mul(exp as u32)
        });
        let delay = delay.min(MAX_PENALTY);
        let until = Instant::now() + delay;
        if state.penalty_until.map(|p| p < until).unwrap_or(true) {
            state.penalty_until = Some(until);
        }
    }
}

/// Parse numeric seconds or an HTTP-date value from a `Retry-After` header.
pub fn parse_retry_after(raw: &str) -> Option<Duration> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    if let Ok(secs) = trimmed.parse::<u64>() {
        return Some(Duration::from_secs(secs));
    }
    let target = parse_http_date(trimmed)?;
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    let delta = target.saturating_sub(now);
    if delta <= 0 {
        Some(Duration::ZERO)
    } else {
        Some(Duration::from_secs(delta as u64))
    }
}
