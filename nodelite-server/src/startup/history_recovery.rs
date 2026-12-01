//! SQLite history initialization recovery with bounded retry backoff.

use std::time::Duration;

use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;
use tracing::{info, warn};

use crate::app_state::ServerReadiness;
use crate::history::HistoryStore;
use crate::registry::NodeRegistry;

const INITIAL_DELAY: Duration = Duration::from_secs(1);
const MAX_DELAY: Duration = Duration::from_secs(60);

pub(super) fn spawn_history_recovery(
    history: HistoryStore,
    readiness: ServerReadiness,
    registry: NodeRegistry,
    shutdown: CancellationToken,
) -> JoinHandle<()> {
    tokio::spawn(retry_history_initialization(
        history,
        readiness,
        registry,
        shutdown,
        INITIAL_DELAY,
        MAX_DELAY,
    ))
}

async fn retry_history_initialization(
    history: HistoryStore,
    readiness: ServerReadiness,
    registry: NodeRegistry,
    shutdown: CancellationToken,
    initial_delay: Duration,
    max_delay: Duration,
) {
    let mut delay = initial_delay;
    loop {
        tokio::select! {
            _ = shutdown.cancelled() => return,
            _ = tokio::time::sleep(delay) => {}
        }

        tokio::select! {
            _ = shutdown.cancelled() => return,
            _ = history.initialize() => {}
        }

        if history.is_available() {
            let node_ids = registry.node_ids().await;
            if let Err(error) = history.reconcile_traffic(&node_ids).await {
                warn!(error = ?error, "failed to reconcile active traffic ledgers after history recovery");
            }
            readiness.mark_history_available(true);
            info!("history database recovered");
            return;
        }

        delay = next_history_recovery_delay(delay, max_delay);
    }
}

fn next_history_recovery_delay(current: Duration, maximum: Duration) -> Duration {
    current.saturating_mul(2).min(maximum)
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;
    use std::time::{Duration, SystemTime, UNIX_EPOCH};

    use tokio_util::sync::CancellationToken;

    use super::{next_history_recovery_delay, retry_history_initialization};
    use crate::app_state::ServerReadiness;
    use crate::history::HistoryStore;
    use crate::registry::NodeRegistry;

    fn unique_temp_dir(name: &str) -> PathBuf {
        let unique = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("system clock should be after the Unix epoch")
            .as_nanos();
        let path = std::env::temp_dir().join(format!("nodelite-history-recovery-{name}-{unique}"));
        std::fs::create_dir_all(&path).expect("temporary directory should be created");
        path
    }

    async fn test_registry(path: &std::path::Path) -> NodeRegistry {
        NodeRegistry::load_with_token_verify_limit(path, 2)
            .await
            .expect("empty registry should load")
    }

    async fn wait_for_attempts(history: &HistoryStore, expected: usize) {
        tokio::time::timeout(Duration::from_secs(2), async {
            while history.initialization_attempts() < expected {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .expect("history initialization retry should occur");
    }

    #[test]
    fn history_retry_backoff_doubles_and_caps() {
        assert_eq!(
            next_history_recovery_delay(Duration::from_secs(1), Duration::from_secs(60)),
            Duration::from_secs(2)
        );
        assert_eq!(
            next_history_recovery_delay(Duration::from_secs(32), Duration::from_secs(60)),
            Duration::from_secs(60)
        );
        assert_eq!(
            next_history_recovery_delay(Duration::from_secs(60), Duration::from_secs(60)),
            Duration::from_secs(60)
        );
    }

    #[tokio::test]
    async fn history_recovers_after_database_path_becomes_available() {
        let root = unique_temp_dir("recover");
        let db_dir = root.join("late-mounted");
        std::fs::write(&db_dir, b"mount is unavailable").expect("blocking file should be created");
        let history = HistoryStore::new(db_dir.join("history.sqlite3"), 1, 2, 128);
        let registry = test_registry(&root.join("registry.json")).await;
        history.initialize().await;
        assert!(!history.is_available());
        assert_eq!(history.initialization_attempts(), 1);

        let readiness = ServerReadiness::new(false);
        let shutdown = CancellationToken::new();
        let task = tokio::spawn(retry_history_initialization(
            history.clone(),
            readiness.clone(),
            registry,
            shutdown,
            Duration::from_millis(100),
            Duration::from_millis(400),
        ));

        tokio::time::sleep(Duration::from_millis(20)).await;
        assert_eq!(history.initialization_attempts(), 1);
        assert!(!readiness.is_ready());
        std::fs::remove_file(&db_dir).expect("blocking file should be removed");
        std::fs::create_dir_all(&db_dir).expect("history directory should become available");

        tokio::time::timeout(Duration::from_secs(2), async {
            while !readiness.is_ready() {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .expect("readiness should recover with the database");
        task.await.expect("recovery task should finish");

        assert!(history.is_available());
        assert_eq!(history.initialization_attempts(), 2);
        assert_eq!(history.writer_start_count(), 1);
        history.initialize().await;
        assert_eq!(history.writer_start_count(), 1);
        history.shutdown().await;
        std::fs::remove_dir_all(root).expect("temporary directory should be removed");
    }

    #[tokio::test]
    async fn permanent_history_failure_backs_off_and_stops_on_shutdown() {
        let root = unique_temp_dir("shutdown");
        let blocked_parent = root.join("permanent-blocker");
        std::fs::write(&blocked_parent, b"permanent database path failure")
            .expect("blocking file should be created");
        let history = HistoryStore::new(blocked_parent.join("history.sqlite3"), 1, 2, 128);
        let registry = test_registry(&root.join("registry.json")).await;
        history.initialize().await;
        assert_eq!(history.initialization_attempts(), 1);

        let readiness = ServerReadiness::new(false);
        let shutdown = CancellationToken::new();
        let task = tokio::spawn(retry_history_initialization(
            history.clone(),
            readiness.clone(),
            registry,
            shutdown.clone(),
            Duration::from_millis(100),
            Duration::from_millis(400),
        ));

        wait_for_attempts(&history, 2).await;
        tokio::time::sleep(Duration::from_millis(20)).await;
        assert_eq!(history.initialization_attempts(), 2);
        assert!(!history.is_available());
        assert!(!readiness.is_ready());

        shutdown.cancel();
        task.await.expect("recovery task should stop on shutdown");
        tokio::time::sleep(Duration::from_millis(120)).await;
        assert_eq!(history.initialization_attempts(), 2);
        std::fs::remove_dir_all(root).expect("temporary directory should be removed");
    }

    #[tokio::test]
    async fn concurrent_history_initialization_starts_only_one_writer() {
        let root = unique_temp_dir("concurrent");
        let history = HistoryStore::new(root.join("history.sqlite3"), 1, 2, 128);
        tokio::join!(history.initialize(), history.initialize());
        assert!(history.is_available());
        assert_eq!(history.initialization_attempts(), 1);
        assert_eq!(history.writer_start_count(), 1);
        history.shutdown().await;
        std::fs::remove_dir_all(root).expect("temporary directory should be removed");
    }
}
