//! 安全审计日志状态机与异步生命周期管理模块。

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::Duration;

use anyhow::{Context, Result, anyhow};
use nodelite_proto::AuditConfig;
use rusqlite::{Connection, params};
use tokio::sync::{Mutex, RwLock, mpsc, oneshot};
use tokio::task::JoinHandle;
use tokio::time::{MissedTickBehavior, interval};
use tokio_util::sync::CancellationToken;
use tracing::{info, warn};

use super::query::query_events;
use super::storage::{
    AUDIT_CHANNEL_CAPACITY, AUDIT_PRUNE_INTERVAL, open_audit_connection, prune_expired_records,
};
use super::throttle::{RateLimitAuditThrottle, throttle_source};
use super::writer::{AuditWriterCommand, AuditWriterContext, run_audit_writer};
use super::{AuditEvent, AuditEventType, AuditLogError, AuditQuery, NewAuditEvent};

#[derive(Clone)]
pub struct AuditLog {
    config: Arc<AuditConfig>,
    sqlite_busy_timeout_secs: u64,
    /// 持久化 SQLite 连接。审计写入属于安全 hot path,不能在每次认证失败时反复 open/prune/chmod。
    connection: Arc<Mutex<Option<Connection>>>,
    writer_tx: Arc<RwLock<Option<mpsc::Sender<AuditWriterCommand>>>>,
    writer_handle: Arc<Mutex<Option<JoinHandle<()>>>>,
    dropped_writes: Arc<AtomicU64>,
    write_failures: Arc<AtomicU64>,
    write_degraded: Arc<AtomicBool>,
    rate_limit_throttle: Arc<RateLimitAuditThrottle>,
}

impl AuditLog {
    pub fn new(config: AuditConfig, sqlite_busy_timeout_secs: u64) -> Self {
        Self {
            config: Arc::new(config),
            sqlite_busy_timeout_secs,
            connection: Arc::new(Mutex::new(None)),
            writer_tx: Arc::new(RwLock::new(None)),
            writer_handle: Arc::new(Mutex::new(None)),
            dropped_writes: Arc::new(AtomicU64::new(0)),
            write_failures: Arc::new(AtomicU64::new(0)),
            write_degraded: Arc::new(AtomicBool::new(false)),
            rate_limit_throttle: Arc::default(),
        }
    }

    pub async fn initialize(&self) -> Result<()> {
        if !self.config.enabled {
            return Ok(());
        }

        let config = Arc::clone(&self.config);
        let sqlite_busy_timeout_secs = self.sqlite_busy_timeout_secs;
        let connection = tokio::task::spawn_blocking(move || {
            let connection = open_audit_connection(&config.db_path, sqlite_busy_timeout_secs)?;
            prune_expired_records(&connection, config.retention_days, config.max_rows)?;
            Ok::<Connection, anyhow::Error>(connection)
        })
        .await
        .context("audit log initialization task failed")??;

        let mut guard = self.connection.lock().await;
        *guard = Some(connection);
        drop(guard);
        self.spawn_writer_task().await;
        Ok(())
    }

    async fn spawn_writer_task(&self) {
        let (tx, rx) = mpsc::channel::<AuditWriterCommand>(AUDIT_CHANNEL_CAPACITY);
        {
            let mut guard = self.writer_tx.write().await;
            *guard = Some(tx);
        }

        let context = AuditWriterContext {
            connection: Arc::clone(&self.connection),
            write_failures: Arc::clone(&self.write_failures),
            write_degraded: Arc::clone(&self.write_degraded),
            batch_max: self.config.writer_batch_max,
            flush_interval: Duration::from_millis(self.config.writer_flush_interval_ms),
        };
        let handle = tokio::spawn(run_audit_writer(rx, context));
        let mut guard = self.writer_handle.lock().await;
        *guard = Some(handle);
    }

    pub async fn record(&self, event: NewAuditEvent) -> Result<()> {
        if !self.should_record(event.event_type) {
            return Ok(());
        }
        let Some(event) = self.throttle_rate_limit(event, std::time::Instant::now()) else {
            return Ok(());
        };

        let guard = self.writer_tx.read().await;
        let Some(tx) = guard.as_ref() else {
            anyhow::bail!("audit writer is not initialized");
        };
        match tx.try_send(AuditWriterCommand::Event(event.bounded())) {
            Ok(()) => Ok(()),
            Err(mpsc::error::TrySendError::Full(_)) => {
                self.dropped_writes.fetch_add(1, Ordering::Relaxed);
                warn!(
                    capacity = AUDIT_CHANNEL_CAPACITY,
                    dropped_total = self.dropped_writes.load(Ordering::Relaxed),
                    "audit writer queue full; dropping event"
                );
                Ok(())
            }
            Err(mpsc::error::TrySendError::Closed(_)) => {
                self.write_failures.fetch_add(1, Ordering::Relaxed);
                anyhow::bail!("audit writer is closed");
            }
        }
    }

    pub(crate) async fn record_and_return_id(&self, event: NewAuditEvent) -> Result<Option<i64>> {
        if !self.should_record(event.event_type) {
            return Ok(None);
        }
        let Some(event) = self.throttle_rate_limit(event, std::time::Instant::now()) else {
            return Ok(None);
        };

        self.flush_pending().await?;
        let event = event.bounded();
        let connection = Arc::clone(&self.connection);
        let id = tokio::task::spawn_blocking(move || {
            let mut guard = connection.blocking_lock();
            let Some(ref mut connection) = *guard else {
                anyhow::bail!("audit connection not initialized");
            };
            insert_single_event(connection, &event)
        })
        .await
        .context("audit record task failed")??;
        Ok(Some(id))
    }

    /// Keyed by source and `reason`, not path, so varying the request path does not
    /// bypass it. Suppressed counts are best-effort: the tail of a burst is only reported if
    /// the same source is blocked again after the window.
    pub(super) fn throttle_rate_limit(
        &self,
        mut event: NewAuditEvent,
        now: std::time::Instant,
    ) -> Option<NewAuditEvent> {
        if event.event_type != AuditEventType::RateLimitExceeded {
            return Some(event);
        }
        let reason = event
            .details
            .get("reason")
            .and_then(serde_json::Value::as_str)
            .unwrap_or_default();
        let suppressed =
            self.rate_limit_throttle
                .admit(&throttle_source(&event.ip_address), reason, now)?;
        if suppressed > 0
            && let Some(details) = event.details.as_object_mut()
        {
            details.insert("suppressed_repeats".to_string(), suppressed.into());
        }
        Some(event)
    }

    pub async fn record_best_effort(&self, event: NewAuditEvent) {
        let event_type = event.event_type;
        if let Err(error) = self.record(event).await {
            warn!(event_type = event_type.as_str(), error = ?error, "failed to persist audit event");
        }
    }

    pub(crate) fn dropped_writes(&self) -> u64 {
        self.dropped_writes.load(Ordering::Relaxed)
    }

    pub(crate) fn enabled(&self) -> bool {
        self.config.enabled
    }

    pub(crate) async fn is_available(&self) -> bool {
        if !self.config.enabled {
            return true;
        }
        self.writer_tx
            .read()
            .await
            .as_ref()
            .is_some_and(|tx| !tx.is_closed())
    }

    pub(crate) fn write_degraded(&self) -> bool {
        self.write_degraded.load(Ordering::Acquire)
    }

    pub(crate) fn write_failures(&self) -> u64 {
        self.write_failures.load(Ordering::Relaxed)
    }

    pub(crate) async fn writer_queue_metrics(&self) -> (u64, u64) {
        let guard = self.writer_tx.read().await;
        let Some(tx) = guard.as_ref() else {
            return (0, 0);
        };
        let capacity = tx.max_capacity();
        let depth = capacity.saturating_sub(tx.capacity());
        (depth as u64, capacity as u64)
    }

    pub async fn query(&self, query: AuditQuery) -> Result<Vec<AuditEvent>, AuditLogError> {
        if !self.config.enabled {
            return Err(AuditLogError::Disabled);
        }
        self.flush_pending().await.map_err(AuditLogError::Query)?;
        let connection = Arc::clone(&self.connection);
        tokio::task::spawn_blocking(move || {
            let guard = connection.blocking_lock();
            let Some(ref connection) = *guard else {
                return Err(AuditLogError::Query(anyhow!(
                    "audit connection not initialized"
                )));
            };
            query_events(connection, &query)
        })
        .await
        .map_err(|error| AuditLogError::Query(anyhow!("audit log query task failed: {error}")))?
    }

    async fn flush_pending(&self) -> Result<()> {
        let tx = {
            let guard = self.writer_tx.read().await;
            guard.as_ref().cloned()
        };
        let Some(tx) = tx else {
            return Ok(());
        };

        let (ack_tx, ack_rx) = oneshot::channel();
        tx.send(AuditWriterCommand::Flush(ack_tx))
            .await
            .context("audit writer is closed")?;
        ack_rx.await.context("audit writer flush was cancelled")
    }

    pub(crate) fn spawn_pruner(&self, shutdown: CancellationToken) -> JoinHandle<()> {
        let audit_log = self.clone();
        tokio::spawn(async move {
            let mut ticker = interval(AUDIT_PRUNE_INTERVAL);
            ticker.set_missed_tick_behavior(MissedTickBehavior::Delay);
            loop {
                tokio::select! {
                    _ = shutdown.cancelled() => break,
                    _ = ticker.tick() => {
                        match audit_log.prune_expired().await {
                            Ok(pruned) => {
                                if pruned > 0 {
                                    info!(pruned, "pruned expired audit records");
                                }
                            }
                            Err(error) => {
                                warn!(error = ?error, "failed to prune expired audit records");
                            }
                        }
                    }
                }
            }
        })
    }

    pub(crate) async fn prune_expired(&self) -> Result<usize> {
        if !self.config.enabled {
            return Ok(0);
        }

        let retention_days = self.config.retention_days;
        let max_rows = self.config.max_rows;
        let connection = Arc::clone(&self.connection);
        tokio::task::spawn_blocking(move || {
            let guard = connection.blocking_lock();
            let Some(ref connection) = *guard else {
                anyhow::bail!("audit connection not initialized");
            };
            prune_expired_records(connection, retention_days, max_rows)
        })
        .await
        .context("audit log prune task failed")?
    }

    pub(crate) async fn shutdown(&self) {
        let sender = {
            let mut guard = self.writer_tx.write().await;
            guard.take()
        };
        drop(sender);

        let handle = {
            let mut guard = self.writer_handle.lock().await;
            guard.take()
        };
        if let Some(handle) = handle
            && let Err(error) = handle.await
        {
            warn!(error = ?error, "audit writer task join failed during shutdown");
        }
    }

    fn should_record(&self, event_type: AuditEventType) -> bool {
        if !self.config.enabled {
            return false;
        }

        match event_type {
            AuditEventType::ManagementAction => true,
            AuditEventType::AgentUpdateRequested => true,
            AuditEventType::LoginSuccess
            | AuditEventType::TotpVerifySuccess
            | AuditEventType::PasskeyVerifySuccess
            | AuditEventType::NodeConnected => self.config.log_successful_auth,
            AuditEventType::LoginFailure
            | AuditEventType::TotpVerifyFailure
            | AuditEventType::PasskeyVerifyFailure => self.config.log_failed_auth,
            AuditEventType::TokenInvalid => self.config.log_token_events,
            AuditEventType::RateLimitExceeded => self.config.log_rate_limit,
        }
    }
}

fn insert_single_event(connection: &mut Connection, event: &NewAuditEvent) -> Result<i64> {
    let details =
        serde_json::to_string(&event.details).context("failed to serialize audit details")?;
    connection
        .execute(
            "INSERT INTO audit_log
             (timestamp, event_type, user, node_id, ip_address, user_agent, success, details)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            params![
                event.timestamp.timestamp(),
                event.event_type.as_str(),
                event.user,
                event.node_id,
                event.ip_address,
                event.user_agent,
                event.success as i64,
                details,
            ],
        )
        .context("failed to insert audit event")?;
    Ok(connection.last_insert_rowid())
}
