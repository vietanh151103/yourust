//! Request rate limiter to keep network traffic low and safe for test accounts.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;
use std::thread;
use std::time::{Duration, Instant};

/// Enforces a minimum interval between outgoing requests across threads.
#[derive(Debug)]
pub struct RateLimiter {
    min_interval: Duration,
    last_request: Mutex<Option<Instant>>,
    count: AtomicU64,
}

impl RateLimiter {
    /// Creates a rate limiter enforcing `min_interval` between requests.
    pub fn new(min_interval: Duration) -> Self {
        Self {
            min_interval,
            last_request: Mutex::new(None),
            count: AtomicU64::new(0),
        }
    }

    /// Blocks if needed until `min_interval` has elapsed since the previous request.
    pub fn acquire(&self) {
        let mut guard = match self.last_request.lock() {
            Ok(g) => g,
            Err(poisoned) => poisoned.into_inner(),
        };

        if let Some(prev) = *guard {
            let elapsed = prev.elapsed();
            if elapsed < self.min_interval {
                thread::sleep(self.min_interval - elapsed);
            }
        }
        *guard = Some(Instant::now());
        self.count.fetch_add(1, Ordering::Relaxed);
    }

    /// Returns total number of permitted requests so far.
    pub fn request_count(&self) -> u64 {
        self.count.load(Ordering::Relaxed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn enforces_min_interval_and_counts_requests() {
        let limiter = RateLimiter::new(Duration::from_millis(30));
        let start = Instant::now();
        limiter.acquire();
        limiter.acquire();
        assert_eq!(limiter.request_count(), 2);
        assert!(start.elapsed() >= Duration::from_millis(25));
    }
}
