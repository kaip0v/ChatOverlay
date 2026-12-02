use std::collections::{HashMap, VecDeque};
use std::time::{Duration, Instant};
use tokio::sync::Mutex;

/// Lightweight sliding-window rate limiter tuned for low-memory VPS deployments.
pub struct SlidingRateLimiter {
    window: Duration,
    max_events: usize,
    buckets: Mutex<HashMap<String, VecDeque<Instant>>>,
}

impl SlidingRateLimiter {
    pub fn new(window: Duration, max_events: usize) -> Self {
        Self {
            window,
            max_events,
            buckets: Mutex::new(HashMap::new()),
        }
    }

    /// Returns `Ok(())` if allowed, or `Err(retry_after_ms)` if rate-limited.
    pub async fn check(&self, key: &str) -> Result<(), u64> {
        let now = Instant::now();
        let mut buckets = self.buckets.lock().await;

        if buckets.len() > 4096 {
            buckets.retain(|_, q| {
                q.back()
                    .map(|t| now.duration_since(*t) < self.window)
                    .unwrap_or(false)
            });
        }

        let q = buckets.entry(key.to_string()).or_default();
        while let Some(front) = q.front() {
            if now.duration_since(*front) >= self.window {
                q.pop_front();
            } else {
                break;
            }
        }

        if q.len() >= self.max_events {
            let oldest = q.front().copied().unwrap_or(now);
            let wait = self.window.saturating_sub(now.duration_since(oldest));
            return Err(wait.as_millis() as u64);
        }

        q.push_back(now);
        Ok(())
    }
}

/// Strict lockout map (e.g., 1 wrong admin key -> blocked for 1 hour).
pub struct IpLockout {
    duration: Duration,
    blocked_until: Mutex<HashMap<String, Instant>>,
}

impl IpLockout {
    pub fn new(duration: Duration) -> Self {
        Self {
            duration,
            blocked_until: Mutex::new(HashMap::new()),
        }
    }

    pub async fn is_blocked(&self, key: &str) -> bool {
        let now = Instant::now();
        let mut map = self.blocked_until.lock().await;
        if let Some(&until) = map.get(key) {
            if now < until {
                return true;
            }
            map.remove(key);
        }
        false
    }

    pub async fn block(&self, key: &str) {
        let now = Instant::now();
        let mut map = self.blocked_until.lock().await;
        if map.len() > 4096 {
            map.retain(|_, &mut until| now < until);
        }
        map.insert(key.to_string(), now + self.duration);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn sliding_limiter_enforces_limit_and_recovers() {
        let limiter = SlidingRateLimiter::new(Duration::from_millis(60), 2);
        assert!(limiter.check("u1").await.is_ok());
        assert!(limiter.check("u1").await.is_ok());
        assert!(limiter.check("u1").await.is_err());
        assert!(limiter.check("u2").await.is_ok());

        tokio::time::sleep(Duration::from_millis(75)).await;
        assert!(limiter.check("u1").await.is_ok());
    }

    #[tokio::test]
    async fn ip_lockout_blocks_immediately_and_expires() {
        let lock = IpLockout::new(Duration::from_millis(60));
        assert!(!lock.is_blocked("ip:1").await);
        lock.block("ip:1").await;
        assert!(lock.is_blocked("ip:1").await);
        tokio::time::sleep(Duration::from_millis(75)).await;
        assert!(!lock.is_blocked("ip:1").await);
    }
}
