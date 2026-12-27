// SPDX-License-Identifier: Apache-2.0
//! A fixed-window, in-process per-key limiter (per-IP limits on public forms).
//!
//! The counters live in the process on every deployment (Valkey is optional, architecture §12 P14), so
//! each process counts on its own. Memory is bounded: the map is cleared of expired windows when it
//! grows past `MAX_KEYS`.

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

const MAX_KEYS: usize = 50_000;

/// A limiter allowing `limit` hits per `window` per key.
#[derive(Debug)]
pub struct RateLimiter {
    limit: u32,
    window: Duration,
    hits: Mutex<HashMap<String, (Instant, u32)>>,
}

impl RateLimiter {
    /// A limiter.
    #[must_use]
    pub fn new(limit: u32, window: Duration) -> Self {
        Self {
            limit,
            window,
            hits: Mutex::new(HashMap::new()),
        }
    }

    /// Whether `key` has used up its window (without recording a hit).
    pub fn exhausted(&self, key: &str) -> bool {
        let Ok(hits) = self.hits.lock() else {
            return false;
        };
        hits.get(key).is_some_and(|(start, n)| {
            Instant::now().duration_since(*start) < self.window && *n >= self.limit
        })
    }

    /// Gives one hit back (a reserved attempt that turned out fine).
    pub fn refund(&self, key: &str) {
        if let Ok(mut hits) = self.hits.lock()
            && let Some(entry) = hits.get_mut(key)
        {
            entry.1 = entry.1.saturating_sub(1);
        }
    }

    /// Records a hit; `false` when the key is over its limit for the current window.
    pub fn allow(&self, key: &str) -> bool {
        let now = Instant::now();
        let Ok(mut hits) = self.hits.lock() else {
            return true;
        };
        if hits.len() > MAX_KEYS {
            let window = self.window;
            hits.retain(|_, (start, _)| now.duration_since(*start) < window);
        }
        let entry = hits.entry(key.to_owned()).or_insert((now, 0));
        if now.duration_since(entry.0) >= self.window {
            *entry = (now, 0);
        }
        entry.1 += 1;
        entry.1 <= self.limit
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn limits_per_key() {
        let limiter = RateLimiter::new(2, Duration::from_secs(600));
        assert!(limiter.allow("1.2.3.4"));
        assert!(limiter.allow("1.2.3.4"));
        assert!(!limiter.allow("1.2.3.4"));
        assert!(limiter.allow("5.6.7.8"));
        assert!(limiter.exhausted("1.2.3.4"));
        assert!(!limiter.exhausted("5.6.7.8"));
        assert!(!limiter.exhausted("9.9.9.9"));
    }
}
