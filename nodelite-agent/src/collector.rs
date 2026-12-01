//! 主机指标采集器入口:按目标平台分派到具体实现。

use std::sync::{Arc, Mutex};

use anyhow::{Context, Result, anyhow};
use nodelite_proto::{AgentConfig, NodeIdentity, NodeSnapshot};
use tokio::sync::Semaphore;

#[cfg(any(target_os = "linux", target_os = "macos"))]
use tracing::warn;

#[cfg(any(target_os = "linux", target_os = "macos"))]
#[path = "collector/shared.rs"]
mod shared;

#[cfg(any(target_os = "linux", test))]
#[path = "collector/mount_probe.rs"]
mod mount_probe;

#[cfg(target_os = "linux")]
#[path = "collector_linux.rs"]
mod collector_linux;
#[cfg(target_os = "linux")]
use collector_linux::{
    HostCollector as PlatformCollector, new_collector as new_platform_collector,
};

#[cfg(target_os = "macos")]
#[path = "collector_macos.rs"]
mod collector_macos;
#[cfg(target_os = "macos")]
use collector_macos::{
    HostCollector as PlatformCollector, new_collector as new_platform_collector,
};

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
#[path = "collector_unsupported.rs"]
mod collector_unsupported;
#[cfg(not(any(target_os = "linux", target_os = "macos")))]
use collector_unsupported::{
    HostCollector as PlatformCollector, new_collector as new_platform_collector,
};

/// 持有跨采样差分状态并安全协调阻塞采样的主机采集器。
pub struct HostCollector {
    state: BlockingCollector<PlatformCollector>,
}

pub fn new_collector() -> HostCollector {
    HostCollector {
        state: BlockingCollector::new(new_platform_collector()),
    }
}

impl HostCollector {
    /// 同步读取节点身份；异步运行路径应使用 [`collect_identity_blocking`]。
    pub fn collect_identity(
        &self,
        config: &AgentConfig,
        agent_version: &str,
    ) -> Result<NodeIdentity> {
        let state = self
            .state
            .state
            .lock()
            .map_err(|_| anyhow!("collector state lock poisoned"))?;
        state.collect_identity(config, agent_version)
    }

    /// 同步读取主机快照；异步运行路径应使用 [`collect_snapshot_blocking`]。
    pub fn collect_snapshot(&mut self, ignored_filesystems: &[String]) -> Result<NodeSnapshot> {
        let mut state = self
            .state
            .state
            .lock()
            .map_err(|_| anyhow!("collector state lock poisoned"))?;
        state.collect_snapshot(ignored_filesystems)
    }
}

struct BlockingCollector<T> {
    state: Arc<Mutex<T>>,
    slot: Arc<Semaphore>,
}

impl<T> BlockingCollector<T> {
    fn new(state: T) -> Self {
        Self {
            state: Arc::new(Mutex::new(state)),
            slot: Arc::new(Semaphore::new(1)),
        }
    }

    async fn run<R, F>(&self, operation: F) -> Result<R>
    where
        T: Send + 'static,
        R: Send + 'static,
        F: FnOnce(&mut T) -> Result<R> + Send + 'static,
    {
        // Why: the blocking task owns shared state and its permit, so cancelling
        // this future cannot replace the collector or start a concurrent sample.
        let permit = Arc::clone(&self.slot)
            .acquire_owned()
            .await
            .context("collector blocking slot closed")?;
        let state = Arc::clone(&self.state);
        tokio::task::spawn_blocking(move || {
            let _permit = permit;
            let mut state = state
                .lock()
                .map_err(|_| anyhow!("collector state lock poisoned"))?;
            operation(&mut state)
        })
        .await
        .context("collector blocking task failed")?
    }
}

/// 在 Tokio 的 blocking 线程池中采集节点标识，避免在异步 worker 线程上执行耗时的文件系统读取或 FFI 调用。
pub async fn collect_identity_blocking(
    collector: &mut HostCollector,
    config: AgentConfig,
    agent_version: String,
) -> Result<NodeIdentity> {
    with_collector_blocking(&collector.state, move |collector| {
        collector.collect_identity(&config, &agent_version)
    })
    .await
}

/// 在 Tokio 的 blocking 线程池中采集主机快照，同时安全维护采集器的差量计算状态。
pub async fn collect_snapshot_blocking(
    collector: &mut HostCollector,
    ignored_filesystems: &[String],
) -> Result<NodeSnapshot> {
    let ignored_filesystems = ignored_filesystems.to_vec();
    with_collector_blocking(&collector.state, move |collector| {
        collector.collect_snapshot(&ignored_filesystems)
    })
    .await
}

async fn with_collector_blocking<S, T, F>(
    collector: &BlockingCollector<S>,
    operation: F,
) -> Result<T>
where
    S: Send + 'static,
    T: Send + 'static,
    F: FnOnce(&mut S) -> Result<T> + Send + 'static,
{
    collector.run(operation).await
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
fn log_network_rate_anomalies(anomalies: shared::NetworkRateAnomalies) {
    for anomaly in [anomalies.rx, anomalies.tx].into_iter().flatten() {
        warn!(
            direction = anomaly.direction.as_str(),
            rate_bytes_per_sec = anomaly.rate_bytes_per_sec,
            baseline_avg_bytes_per_sec = anomaly.baseline_avg_bytes_per_sec,
            effective_baseline_bytes_per_sec = anomaly.effective_baseline_bytes_per_sec,
            multiplier = anomaly.multiplier,
            sample_count = anomaly.sample_count,
            "network rate is more than 100x above recent baseline; keeping sample",
        );
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use anyhow::anyhow;

    use super::{BlockingCollector, new_collector, with_collector_blocking};

    #[tokio::test(flavor = "current_thread")]
    async fn collector_blocking_helper_keeps_async_runtime_responsive() {
        let collector = new_collector();
        let blocking = with_collector_blocking(&collector.state, |_collector| {
            std::thread::sleep(Duration::from_millis(50));
            Err::<(), _>(anyhow!("finished after blocking sleep"))
        });
        tokio::pin!(blocking);

        tokio::select! {
            _ = tokio::time::sleep(Duration::from_millis(10)) => {}
            result = &mut blocking => panic!("blocking collector finished too early: {result:?}"),
        }

        let error = blocking
            .await
            .expect_err("test operation should return its sentinel error");
        assert!(error.to_string().contains("finished after blocking sleep"));
    }

    #[tokio::test(flavor = "current_thread")]
    async fn cancelled_wait_keeps_state_and_serializes_followup_collection() {
        let collector = BlockingCollector::new(0_usize);
        let (started_tx, started_rx) = tokio::sync::oneshot::channel();
        let (release_tx, release_rx) = std::sync::mpsc::channel();

        let first = collector.run(move |state| {
            *state += 1;
            let _ = started_tx.send(());
            release_rx
                .recv()
                .map_err(|error| anyhow!("release first collection: {error}"))?;
            Ok(*state)
        });
        assert!(
            tokio::time::timeout(Duration::from_millis(10), first)
                .await
                .is_err()
        );
        tokio::time::timeout(Duration::from_secs(1), started_rx)
            .await
            .expect("first blocking collection should start")
            .expect("first blocking collection should signal start");

        let (second_started_tx, mut second_started_rx) = tokio::sync::oneshot::channel();
        let second = collector.run(move |state| {
            let _ = second_started_tx.send(());
            *state += 1;
            Ok(*state)
        });
        tokio::pin!(second);

        tokio::select! {
            result = &mut second => panic!("follow-up collection bypassed the active slot: {result:?}"),
            _ = tokio::time::sleep(Duration::from_millis(10)) => {}
        }
        assert!(second_started_rx.try_recv().is_err());

        release_tx
            .send(())
            .expect("release first blocking collection");
        assert_eq!(
            second.await.expect("follow-up collection should complete"),
            2
        );
        assert!(second_started_rx.try_recv().is_ok());
    }
}
