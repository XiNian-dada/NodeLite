//! 历史只读查询的并发限制与等待指标。

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Instant;

use tokio::sync::{OwnedSemaphorePermit, Semaphore, TryAcquireError};
use tokio::time::timeout;

const MAX_WAITERS_PER_PERMIT: usize = 4;
const DEFAULT_QUERY_WAIT_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(5);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum HistoryQueryAcquireError {
    Closed,
    QueueFull,
    WaitTimedOut,
}

#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct HistoryQueryRuntimeMetrics {
    pub(crate) permits_in_use: u64,
    pub(crate) waiting: u64,
    pub(crate) limit: u64,
    pub(crate) acquisitions_total: u64,
    pub(crate) waits_total: u64,
    pub(crate) wait_seconds_total: f64,
}

#[derive(Clone)]
pub(super) struct HistoryQueryLimiter {
    limit: usize,
    semaphore: Arc<Semaphore>,
    waiting_slots: Arc<Semaphore>,
    wait_timeout: std::time::Duration,
    permits_in_use: Arc<AtomicU64>,
    waiting: Arc<AtomicU64>,
    acquisitions_total: Arc<AtomicU64>,
    waits_total: Arc<AtomicU64>,
    wait_nanos_total: Arc<AtomicU64>,
}

impl HistoryQueryLimiter {
    pub(super) fn new(limit: usize) -> Self {
        let limit = limit.max(1);
        Self::with_wait_limits(
            limit,
            limit.saturating_mul(MAX_WAITERS_PER_PERMIT),
            DEFAULT_QUERY_WAIT_TIMEOUT,
        )
    }

    fn with_wait_limits(
        limit: usize,
        waiting_limit: usize,
        wait_timeout: std::time::Duration,
    ) -> Self {
        let limit = limit.max(1);
        Self {
            limit,
            semaphore: Arc::new(Semaphore::new(limit)),
            waiting_slots: Arc::new(Semaphore::new(waiting_limit)),
            wait_timeout,
            permits_in_use: Arc::new(AtomicU64::new(0)),
            waiting: Arc::new(AtomicU64::new(0)),
            acquisitions_total: Arc::new(AtomicU64::new(0)),
            waits_total: Arc::new(AtomicU64::new(0)),
            wait_nanos_total: Arc::new(AtomicU64::new(0)),
        }
    }

    pub(super) async fn acquire(&self) -> Result<HistoryQueryPermit, HistoryQueryAcquireError> {
        let semaphore = Arc::clone(&self.semaphore);
        let permit = match Arc::clone(&semaphore).try_acquire_owned() {
            Ok(permit) => permit,
            Err(TryAcquireError::NoPermits) => {
                let waiting_slot = Arc::clone(&self.waiting_slots)
                    .try_acquire_owned()
                    .map_err(|error| match error {
                        TryAcquireError::NoPermits => HistoryQueryAcquireError::QueueFull,
                        TryAcquireError::Closed => HistoryQueryAcquireError::Closed,
                    })?;
                self.waits_total.fetch_add(1, Ordering::Relaxed);
                let waiting_guard = WaitingQueryGuard::new(
                    Arc::clone(&self.waiting),
                    Arc::clone(&self.wait_nanos_total),
                );
                let result = timeout(self.wait_timeout, semaphore.acquire_owned()).await;
                drop(waiting_guard);
                drop(waiting_slot);
                match result {
                    Ok(Ok(permit)) => permit,
                    Ok(Err(_)) => return Err(HistoryQueryAcquireError::Closed),
                    Err(_) => return Err(HistoryQueryAcquireError::WaitTimedOut),
                }
            }
            Err(TryAcquireError::Closed) => return Err(HistoryQueryAcquireError::Closed),
        };
        self.acquisitions_total.fetch_add(1, Ordering::Relaxed);
        Ok(HistoryQueryPermit::new(
            permit,
            Arc::clone(&self.permits_in_use),
        ))
    }

    pub(super) fn metrics(&self) -> HistoryQueryRuntimeMetrics {
        HistoryQueryRuntimeMetrics {
            permits_in_use: self.permits_in_use.load(Ordering::Relaxed),
            waiting: self.waiting.load(Ordering::Relaxed),
            limit: self.limit as u64,
            acquisitions_total: self.acquisitions_total.load(Ordering::Relaxed),
            waits_total: self.waits_total.load(Ordering::Relaxed),
            wait_seconds_total: self.wait_nanos_total.load(Ordering::Relaxed) as f64
                / 1_000_000_000.0,
        }
    }
}

struct WaitingQueryGuard {
    waiting: Arc<AtomicU64>,
    wait_nanos_total: Arc<AtomicU64>,
    started_at: Instant,
}

impl WaitingQueryGuard {
    fn new(waiting: Arc<AtomicU64>, wait_nanos_total: Arc<AtomicU64>) -> Self {
        waiting.fetch_add(1, Ordering::Relaxed);
        Self {
            waiting,
            wait_nanos_total,
            started_at: Instant::now(),
        }
    }
}

impl Drop for WaitingQueryGuard {
    fn drop(&mut self) {
        self.waiting.fetch_sub(1, Ordering::Relaxed);
        let waited_nanos = u64::try_from(self.started_at.elapsed().as_nanos()).unwrap_or(u64::MAX);
        self.wait_nanos_total
            .fetch_add(waited_nanos, Ordering::Relaxed);
    }
}

pub(super) struct HistoryQueryPermit {
    _permit: OwnedSemaphorePermit,
    permits_in_use: Arc<AtomicU64>,
}

impl HistoryQueryPermit {
    fn new(permit: OwnedSemaphorePermit, permits_in_use: Arc<AtomicU64>) -> Self {
        permits_in_use.fetch_add(1, Ordering::Relaxed);
        Self {
            _permit: permit,
            permits_in_use,
        }
    }
}

impl Drop for HistoryQueryPermit {
    fn drop(&mut self) {
        self.permits_in_use.fetch_sub(1, Ordering::Relaxed);
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::{HistoryQueryAcquireError, HistoryQueryLimiter};

    #[tokio::test]
    async fn rejects_waiters_beyond_the_configured_queue_capacity() {
        let limiter = HistoryQueryLimiter::with_wait_limits(1, 2, Duration::from_secs(1));
        let active = limiter
            .acquire()
            .await
            .expect("first permit should be available");
        let tasks = (0..2)
            .map(|_| {
                let limiter = limiter.clone();
                tokio::spawn(async move { limiter.acquire().await })
            })
            .collect::<Vec<_>>();

        tokio::time::timeout(Duration::from_secs(1), async {
            while limiter.metrics().waiting != 2 {
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("both queued requests should be counted");

        assert!(matches!(
            limiter.acquire().await,
            Err(HistoryQueryAcquireError::QueueFull)
        ));
        assert_eq!(limiter.metrics().waiting, 2);

        drop(active);
        for task in tasks {
            let permit = task
                .await
                .expect("queued request should not panic")
                .expect("queued request should acquire after release");
            drop(permit);
        }
        let metrics = limiter.metrics();
        assert_eq!(metrics.waiting, 0);
        assert_eq!(metrics.permits_in_use, 0);
        assert_eq!(metrics.acquisitions_total, 3);
        assert_eq!(metrics.waits_total, 2);
    }

    #[tokio::test]
    async fn wait_timeout_releases_queue_slot_and_waiting_metrics() {
        let limiter = HistoryQueryLimiter::with_wait_limits(1, 1, Duration::from_millis(10));
        let active = limiter
            .acquire()
            .await
            .expect("first permit should be available");

        assert!(matches!(
            limiter.acquire().await,
            Err(HistoryQueryAcquireError::WaitTimedOut)
        ));
        assert_eq!(limiter.metrics().waiting, 0);
        assert_eq!(limiter.metrics().permits_in_use, 1);

        drop(active);
        let recovered = limiter.acquire().await.expect("permit should recover");
        drop(recovered);
        let metrics = limiter.metrics();
        assert_eq!(metrics.waiting, 0);
        assert_eq!(metrics.permits_in_use, 0);
        assert_eq!(metrics.acquisitions_total, 2);
        assert!(metrics.wait_seconds_total > 0.0);
    }

    #[tokio::test]
    async fn cancelled_waiter_releases_queue_slot_and_waiting_metrics() {
        let limiter = HistoryQueryLimiter::with_wait_limits(1, 1, Duration::from_secs(1));
        let active = limiter
            .acquire()
            .await
            .expect("first permit should be available");
        let waiting_limiter = limiter.clone();
        let waiting = tokio::spawn(async move { waiting_limiter.acquire().await });

        tokio::time::timeout(Duration::from_secs(1), async {
            while limiter.metrics().waiting != 1 {
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("request should enter the bounded queue");
        waiting.abort();
        let error = match waiting.await {
            Err(error) => error,
            Ok(_) => panic!("cancelled waiter should not complete"),
        };
        assert!(error.is_cancelled());
        assert_eq!(limiter.metrics().waiting, 0);

        let another_waiter = limiter.clone();
        let another = tokio::spawn(async move { another_waiter.acquire().await });
        tokio::time::timeout(Duration::from_secs(1), async {
            while limiter.metrics().waiting != 1 {
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("cancelled queue slot should be reusable");
        drop(active);
        let permit = another
            .await
            .expect("task should not panic")
            .expect("permit should recover");
        drop(permit);
        assert_eq!(limiter.metrics().waiting, 0);
        assert_eq!(limiter.metrics().permits_in_use, 0);
    }
}
