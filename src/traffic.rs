//! Shared aggregate payload budget. Each worker writes only after claiming bytes;
//! TLS/TCP framing and bounded socket/read buffers are outside the payload cap.
use std::{
    sync::{
        Mutex,
        atomic::{AtomicU8, Ordering},
    },
    thread,
    time::{Duration, Instant},
};

const MAX_BURST: f64 = 64. * 1024.;
pub const LIMITS: [u64; 4] = [0, 256 * 1024, 1024 * 1024, 5 * 1024 * 1024];

#[derive(Debug)]
struct Budget {
    rate: u64,
    tokens: f64,
    updated: Instant,
}

#[derive(Debug)]
pub struct Traffic(Mutex<Budget>);
impl Traffic {
    pub fn new(rate: u64) -> Self {
        Self(Mutex::new(Budget {
            rate,
            tokens: 0.,
            updated: Instant::now(),
        }))
    }
    pub fn set_rate(&self, rate: u64) {
        if let Ok(mut budget) = self.0.lock() {
            if budget.rate != rate {
                budget.rate = rate;
                budget.tokens = 0.;
                budget.updated = Instant::now();
            }
        }
    }
    /// False means cancelled/paused (or a poisoned budget). Never sleep holding the lock.
    pub fn acquire(&self, n: usize, control: &AtomicU8) -> bool {
        let mut remaining = n as f64;
        while remaining > 0. {
            if control.load(Ordering::Relaxed) != crate::engine::RUN {
                return false;
            }
            let delay = {
                let Ok(mut b) = self.0.lock() else {
                    return false;
                };
                if b.rate == 0 {
                    return true;
                }
                let now = Instant::now();
                b.tokens = (b.tokens + now.duration_since(b.updated).as_secs_f64() * b.rate as f64)
                    .min(MAX_BURST);
                b.updated = now;
                let take = b.tokens.min(remaining);
                b.tokens -= take;
                remaining -= take;
                if remaining <= 0. {
                    return true;
                }
                Duration::from_secs_f64((remaining / b.rate as f64).clamp(0.001, 0.025))
            };
            thread::sleep(delay);
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn aggregate_budget_and_dynamic_release() {
        let limiter = Traffic::new(512 * 1024);
        let control = AtomicU8::new(crate::engine::RUN);
        let start = Instant::now();
        thread::scope(|scope| {
            for _ in 0..4 {
                let l = &limiter;
                let c = &control;
                scope.spawn(move || assert!(l.acquire(64 * 1024, c)));
            }
        });
        assert!(start.elapsed() >= Duration::from_millis(480));
        limiter.set_rate(0);
        let start = Instant::now();
        assert!(limiter.acquire(1024 * 1024, &control));
        assert!(start.elapsed() < Duration::from_millis(100));
        control.store(crate::engine::PAUSE, Ordering::Relaxed);
        assert!(!limiter.acquire(64 * 1024, &control));
    }
}
