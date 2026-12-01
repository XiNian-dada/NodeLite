//! 历史数据存储:把 `NodeStatus` 中的关键指标写入本地 SQLite 表,
//! 供前端绘制趋势图。设计目标:
//!
//! - 不阻塞实时 WebSocket 流程:`record_status` 只做"节流检查 + push 到 channel",
//!   真正的 SQLite I/O 在独立的 writer task 中以 batch transaction 形式执行;
//! - 节流:同一节点两次写入至少间隔 `DEFAULT_HISTORY_WRITE_INTERVAL_SECS` 秒;
//! - 自清理:每 5 分钟最多触发一次 `DELETE`,把超过保留期的旧记录删除;
//! - 自降级:数据库初始化失败时不阻断服务,而是把 `available=false`,实时视图照常运行;
//! - 背压:bounded channel + try_send,溢出时记日志并自增 dropped 计数,
//!   而不是反压实时心跳路径(实时数据比历史趋势更重要)。
//! - 对外暴露的查询入口统一返回 [`HistoryError`],让 handler 可以按类别区分
//!   "任务调度失败" / "连接未初始化" / "查询本身失败",而不是匹配错误字符串。

mod cache;
mod diagnostics;
mod init;
mod peaks;
mod query;
mod query_limit;
#[cfg(test)]
mod test_probe;
mod traffic;
mod writer;

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;
#[cfg(test)]
use std::sync::atomic::AtomicUsize;
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU64, Ordering};
use std::time::{Duration, Instant};

use anyhow::{Context, anyhow};
use nodelite_proto::timestamp::UtcTimestamp;
use nodelite_proto::{
    DEFAULT_HISTORY_RETENTION_HOURS, DEFAULT_HISTORY_WRITE_INTERVAL_SECS,
    DEFAULT_HISTORY_WRITER_BATCH_MAX, DEFAULT_HISTORY_WRITER_FLUSH_INTERVAL_MS, HistoryPoint,
    NodeStatus,
};
use parking_lot::Mutex as ParkingLotMutex;
use rusqlite::Connection;
use tokio::sync::{Mutex, RwLock, mpsc};
use tokio::task::JoinHandle;
use tracing::{error, warn};

use self::init::{initialize_database, open_read_connection};
#[cfg(test)]
use self::query::HISTORY_QUERY_SQL;
use self::query::{HistoryQueryError, query_history_between};
pub(crate) use self::query_limit::HistoryQueryRuntimeMetrics;
use self::query_limit::{HistoryQueryAcquireError, HistoryQueryLimiter, HistoryQueryPermit};
#[cfg(test)]
use self::test_probe::HistoryQueryProbe;
pub(crate) use self::traffic::{TrafficLedgerHealth, TrafficPersistenceError, TrafficSample};
use self::traffic::{TrafficTracker, TrafficUsage};
#[cfg(test)]
use self::writer::{
    HISTORY_PRUNE_BATCH_ROWS, prune_history_before, sqlite_busy_retry_delay, write_history_point,
};
use self::writer::{WriterContext, build_history_point, run_history_writer};
use crate::queue::{QueueSendError, bounded_mpsc_channel, record_dropped_write, try_enqueue};
use crate::registry::TrafficAccounting;

pub(crate) use self::cache::HistoryCacheMetrics;
use self::cache::{CacheKey, HistoryQueryCache};
pub(crate) use self::diagnostics::HistoryWriteMetrics;

/// SQLite 在并发写入冲突时的等待时长。
const SQLITE_BUSY_MAX_RETRIES: u32 = 10;
const SQLITE_BUSY_RETRY_BASE_MS: u64 = 50;
const SQLITE_BUSY_RETRY_MAX_MS: u64 = 1_000;

/// Writer 任务的 channel 容量。1000 节点 × 1Hz 上报理论峰值是 1000 msg/s,
/// 在 100ms flush 间隔下,稳态 backlog ≤ ~100。1024 留出 10x 余量
/// (突发重连 / Burst 上报),仍然不至于让 record_status 真的被反压。
const HISTORY_CHANNEL_CAPACITY: usize = 1024;
/// 距上一次 DELETE 至少要过这么长时间才再次触发清理。
const HISTORY_PRUNE_MIN_INTERVAL: Duration = Duration::from_secs(300);
/// 条目数只作为异常小对象下的第二道防线,主要内存约束由字节预算提供。
const HISTORY_CACHE_CAPACITY: usize = 200;
/// 查询缓存的估算内存硬预算。当前默认允许约 40-80 个常见 480 点查询结果。
const HISTORY_CACHE_MAX_BYTES: usize = 8 * 1024 * 1024;
/// 缓存条目有效期:1 秒内的重复查询直接返回缓存。
/// 短 TTL 确保快速写入场景（如测试 seed）能及时看到新数据,
/// 同时仍能为真实高频刷新（浏览器每秒轮询）提供缓存收益。
const HISTORY_CACHE_TTL: Duration = Duration::from_secs(1);
pub type HistoryResult<T> = std::result::Result<T, HistoryError>;

/// 历史查询路径对外暴露的稳定错误边界。
#[derive(Debug)]
pub enum HistoryError {
    Query(anyhow::Error),
    TaskFailed(anyhow::Error),
    QueryQueueFull,
    QueryWaitTimedOut,
}

impl std::fmt::Display for HistoryError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Query(_) => f.write_str("history query failed"),
            Self::TaskFailed(_) => f.write_str("history query task failed"),
            Self::QueryQueueFull => f.write_str("history query queue is full"),
            Self::QueryWaitTimedOut => f.write_str("history query wait timed out"),
        }
    }
}

impl std::error::Error for HistoryError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Query(error) | Self::TaskFailed(error) => Some(error.root_cause()),
            Self::QueryQueueFull | Self::QueryWaitTimedOut => None,
        }
    }
}

impl From<HistoryQueryError> for HistoryError {
    fn from(error: HistoryQueryError) -> Self {
        Self::Query(anyhow!(error))
    }
}

/// 对外暴露的历史存储句柄,可被低成本克隆给多个异步任务。
#[derive(Clone)]
pub struct HistoryStore {
    db_path: Arc<PathBuf>,
    available: Arc<AtomicBool>,
    initialize_lock: Arc<Mutex<()>>,
    /// 持久化 SQLite 写连接,由 writer task 短暂持有。
    write_connection: Arc<Mutex<Option<Connection>>>,
    /// 节点 → 上一次成功节流通过的时间。每次 record_status 只做一次
    /// lock 往返(check + enqueue + 乐观更新),guard 不跨越任何 await/spawn_blocking,
    /// 因此与 SQLite I/O 解耦。
    last_written_at: Arc<Mutex<HashMap<String, Instant>>>,
    /// 最近一次执行清理删除的 Unix 时间戳(0 = 从未)。Writer task 内部更新,
    /// 用 AtomicI64 避免再多一把 mutex。
    last_pruned_at: Arc<AtomicI64>,
    /// WAL/SHM 文件通常在第一次真实写入后才出现,此标志确保后续权限加固只做一次。
    artifacts_hardened_after_write: Arc<AtomicBool>,
    /// SQLite 忙等待超时(秒)。
    sqlite_busy_timeout_secs: u64,
    /// 每个临时只读连接的 SQLite 私有 page cache(KiB)。None 仅供测试旧版默认值。
    history_read_cache_kib: Option<u64>,
    /// 一次事务里最多打包多少条 INSERT。
    writer_batch_max: usize,
    /// 当前 batch 在内存中的最长停留时间。
    writer_flush_interval: Duration,
    /// Writer task 的入口。Some 表示已初始化;关停时清空以让 record_status 进入空操作分支。
    writer_tx: Arc<RwLock<Option<mpsc::Sender<HistoryPoint>>>>,
    /// Writer task 的 join handle,用于在关停时显式 await。
    writer_handle: Arc<Mutex<Option<JoinHandle<()>>>>,
    traffic: TrafficTracker,
    // 将配额查询/入队与节点吊销串行化，防止正在投递中的样本使已被吊销的流量账本意外复活。
    pub(crate) traffic_lifecycle_lock: Arc<Mutex<()>>,
    /// 历史写入被静默丢弃的总数(channel 满或已关闭)。监控该值可观察反压。
    dropped_writes: Arc<AtomicU64>,
    write_metrics: Arc<ParkingLotMutex<HistoryWriteMetrics>>,
    /// 查询结果 LRU 缓存,减少重复聚合的开销。使用 parking_lot::Mutex 降低锁竞争。
    query_cache: Arc<ParkingLotMutex<HistoryQueryCache>>,
    query_limiter: HistoryQueryLimiter,
    #[cfg(test)]
    query_probe: Option<Arc<HistoryQueryProbe>>,
    #[cfg(test)]
    initialization_attempts: Arc<AtomicUsize>,
    #[cfg(test)]
    writer_start_count: Arc<AtomicUsize>,
}

impl HistoryStore {
    pub fn new(
        db_path: PathBuf,
        sqlite_busy_timeout_secs: u64,
        query_limit: usize,
        history_read_cache_kib: u64,
    ) -> Self {
        Self::new_with_options(
            db_path,
            sqlite_busy_timeout_secs,
            query_limit,
            Some(history_read_cache_kib),
            DEFAULT_HISTORY_WRITER_BATCH_MAX,
            Duration::from_millis(DEFAULT_HISTORY_WRITER_FLUSH_INTERVAL_MS),
        )
    }

    pub(crate) fn new_with_writer_schedule(
        db_path: PathBuf,
        sqlite_busy_timeout_secs: u64,
        query_limit: usize,
        history_read_cache_kib: u64,
        writer_batch_max: usize,
        writer_flush_interval: Duration,
    ) -> Self {
        let mut store = Self::new(
            db_path,
            sqlite_busy_timeout_secs,
            query_limit,
            history_read_cache_kib,
        );
        store.writer_batch_max = writer_batch_max;
        store.writer_flush_interval = writer_flush_interval;
        store
    }

    #[cfg(feature = "bench-internals")]
    pub(crate) fn new_with_default_read_cache(
        db_path: PathBuf,
        sqlite_busy_timeout_secs: u64,
        query_limit: usize,
    ) -> Self {
        Self::new_with_options(
            db_path,
            sqlite_busy_timeout_secs,
            query_limit,
            None,
            DEFAULT_HISTORY_WRITER_BATCH_MAX,
            Duration::from_millis(DEFAULT_HISTORY_WRITER_FLUSH_INTERVAL_MS),
        )
    }

    fn new_with_options(
        db_path: PathBuf,
        sqlite_busy_timeout_secs: u64,
        query_limit: usize,
        history_read_cache_kib: Option<u64>,
        writer_batch_max: usize,
        writer_flush_interval: Duration,
    ) -> Self {
        let db_path = Arc::new(db_path);
        Self {
            db_path: Arc::clone(&db_path),
            available: Arc::new(AtomicBool::new(false)),
            initialize_lock: Arc::new(Mutex::new(())),
            write_connection: Arc::new(Mutex::new(None)),
            last_written_at: Arc::new(Mutex::new(HashMap::new())),
            last_pruned_at: Arc::new(AtomicI64::new(0)),
            artifacts_hardened_after_write: Arc::new(AtomicBool::new(false)),
            sqlite_busy_timeout_secs,
            history_read_cache_kib,
            writer_batch_max,
            writer_flush_interval,
            writer_tx: Arc::new(RwLock::new(None)),
            writer_handle: Arc::new(Mutex::new(None)),
            traffic: TrafficTracker::new(Arc::clone(&db_path), sqlite_busy_timeout_secs),
            traffic_lifecycle_lock: Arc::new(Mutex::new(())),
            dropped_writes: Arc::new(AtomicU64::new(0)),
            write_metrics: Arc::new(ParkingLotMutex::new(HistoryWriteMetrics::default())),
            query_cache: Arc::new(ParkingLotMutex::new(HistoryQueryCache::new(
                std::num::NonZeroUsize::new(HISTORY_CACHE_CAPACITY)
                    .unwrap_or(std::num::NonZeroUsize::MIN),
                HISTORY_CACHE_MAX_BYTES,
                HISTORY_CACHE_TTL,
            ))),
            query_limiter: HistoryQueryLimiter::new(query_limit),
            #[cfg(test)]
            query_probe: None,
            #[cfg(test)]
            initialization_attempts: Arc::new(AtomicUsize::new(0)),
            #[cfg(test)]
            writer_start_count: Arc::new(AtomicUsize::new(0)),
        }
    }

    #[cfg(test)]
    fn with_query_probe(mut self, query_probe: Arc<HistoryQueryProbe>) -> Self {
        self.query_probe = Some(query_probe);
        self
    }

    /// 初始化数据库 + 启动 writer task。失败不会抛出,仅记录警告并保持 `available=false`。
    pub async fn initialize(&self) {
        let _initialize_guard = self.initialize_lock.lock().await;
        if self.is_available() {
            return;
        }
        #[cfg(test)]
        self.initialization_attempts.fetch_add(1, Ordering::Relaxed);

        let db_path = Arc::clone(&self.db_path);
        let sqlite_busy_timeout_secs = self.sqlite_busy_timeout_secs;
        let result = tokio::task::spawn_blocking(move || {
            let write_connection = initialize_database(db_path.as_ref(), sqlite_busy_timeout_secs)?;
            anyhow::Ok(write_connection)
        })
        .await
        .context("history database task failed");

        match result {
            Ok(Ok(write_connection)) => {
                {
                    let mut guard = self.write_connection.lock().await;
                    *guard = Some(write_connection);
                }
                self.spawn_writer_task().await;
                self.traffic
                    .start(traffic::TRAFFIC_LOAD_RETRY_INTERVAL)
                    .await;
                self.available.store(true, Ordering::Relaxed);
            }
            Ok(Err(error)) => {
                error!(
                    error = ?error,
                    "history database unavailable; real-time views will continue"
                );
            }
            Err(error) => {
                error!(error = ?error, "history database initialization join failed");
            }
        }
    }

    /// 启动后台 writer task:消费 channel,做 batch transaction 写入。
    async fn spawn_writer_task(&self) {
        #[cfg(test)]
        self.writer_start_count.fetch_add(1, Ordering::Relaxed);

        let (tx, rx) = bounded_mpsc_channel(HISTORY_CHANNEL_CAPACITY);
        {
            let mut guard = self.writer_tx.write().await;
            *guard = Some(tx);
        }
        let context = WriterContext {
            db_path: Arc::clone(&self.db_path),
            write_connection: Arc::clone(&self.write_connection),
            last_pruned_at: Arc::clone(&self.last_pruned_at),
            artifacts_hardened_after_write: Arc::clone(&self.artifacts_hardened_after_write),
            batch_max: self.writer_batch_max,
            flush_interval: self.writer_flush_interval,
            metrics: Arc::clone(&self.write_metrics),
        };
        let handle = tokio::spawn(run_history_writer(rx, context));
        let mut guard = self.writer_handle.lock().await;
        *guard = Some(handle);
    }

    pub fn is_available(&self) -> bool {
        self.available.load(Ordering::Relaxed)
    }

    #[cfg(test)]
    pub(crate) fn initialization_attempts(&self) -> usize {
        self.initialization_attempts.load(Ordering::Relaxed)
    }

    #[cfg(test)]
    pub(crate) fn writer_start_count(&self) -> usize {
        self.writer_start_count.load(Ordering::Relaxed)
    }

    pub(crate) fn write_metrics(&self) -> HistoryWriteMetrics {
        *self.write_metrics.lock()
    }

    /// 统计有多少次 record_status 因为 channel 满而被静默丢弃。
    /// 监控接入后,这个计数应当长期保持在 0;持续非零表示 batch 速率跟不上上报速率。
    pub fn dropped_writes(&self) -> u64 {
        self.dropped_writes.load(Ordering::Relaxed)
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

    pub(crate) fn query_cache_metrics(&self) -> HistoryCacheMetrics {
        self.query_cache.lock().metrics()
    }

    pub(crate) fn prune_query_cache(&self) -> usize {
        self.query_cache.lock().prune_expired(Instant::now())
    }

    pub(crate) fn query_runtime_metrics(&self) -> HistoryQueryRuntimeMetrics {
        self.query_limiter.metrics()
    }

    async fn acquire_query_permit(&self) -> HistoryResult<HistoryQueryPermit> {
        self.query_limiter
            .acquire()
            .await
            .map_err(|error| match error {
                HistoryQueryAcquireError::Closed => {
                    HistoryError::TaskFailed(anyhow!("history query limiter closed"))
                }
                HistoryQueryAcquireError::QueueFull => HistoryError::QueryQueueFull,
                HistoryQueryAcquireError::WaitTimedOut => HistoryError::QueryWaitTimedOut,
            })
    }

    fn cached_query(&self, cache_key: &CacheKey) -> Option<Vec<HistoryPoint>> {
        self.query_cache.lock().get(cache_key, Instant::now())
    }

    /// 尝试把一次节点状态记录到历史表。
    ///
    /// 节流通过 + channel 有空闲槽位时立即返回;否则静默 drop 并自增计数。
    /// 调用方(WebSocket 心跳路径)永远不会因为 SQLite I/O 而被阻塞。
    pub async fn record_status(&self, status: &NodeStatus) {
        self.record_status_with_builder(status, build_history_point)
            .await;
    }

    /// 记录一个配置了流量套餐的节点的累计网卡计数，并返回本自然月的已用流量。
    pub(crate) async fn record_traffic(
        &self,
        node_id: &str,
        sample: TrafficSample,
        accounting: TrafficAccounting,
        enabled: bool,
    ) -> Result<Option<TrafficUsage>, TrafficPersistenceError> {
        if !self.is_available() {
            return Err(TrafficPersistenceError::Unavailable);
        }
        self.traffic
            .record(node_id, sample, accounting, enabled)
            .await
    }

    pub(crate) fn traffic_health(&self) -> TrafficLedgerHealth {
        self.traffic.health()
    }

    pub(crate) fn take_traffic_recovered(&self) -> bool {
        self.traffic.take_recovered_after_startup()
    }

    pub(crate) fn mark_traffic_recovered(&self) {
        self.traffic.mark_recovered_after_startup();
    }

    pub(crate) fn traffic_throttle_hold_expired(&self) -> bool {
        self.traffic
            .throttle_hold_expired(nodelite_proto::timestamp::UtcTimestamp::now())
    }

    pub(crate) async fn traffic_usages(&self) -> Vec<TrafficUsage> {
        self.traffic.usages().await
    }

    pub(crate) async fn forget_traffic(
        &self,
        node_id: &str,
    ) -> Result<(), TrafficPersistenceError> {
        self.last_written_at.lock().await.remove(node_id);
        self.traffic.remove_nodes(vec![node_id.to_string()]).await
    }

    pub(crate) async fn reconcile_traffic(
        &self,
        live_node_ids: &[String],
    ) -> Result<(), TrafficPersistenceError> {
        self.traffic.retain_nodes(live_node_ids).await
    }

    async fn record_status_with_builder<F>(&self, status: &NodeStatus, build_point: F)
    where
        F: FnOnce(&NodeStatus) -> Option<HistoryPoint>,
    {
        if !self.is_available() {
            return;
        }

        // 先取 writer sender 再进节流 mutex,避免持有 mutex 时再 await 另一把锁。
        // writer_tx 的写者只有初始化/关停两处,这次读锁几乎无竞争。
        let tx = {
            let guard = self.writer_tx.read().await;
            guard.as_ref().cloned()
        };
        let Some(tx) = tx else {
            return;
        };

        // 单次 mutex 往返完成"节流检查 + enqueue + 更新水位"。
        // 检查在 build_point 之前,被节流的心跳(常态路径)不付出构造样本的成本;
        // guard 跨越的全部是同步操作,不会把锁持有期拖进任何 await。
        let now = Instant::now();
        let mut throttle = self.last_written_at.lock().await;
        if let Some(previous) = throttle.get(status.identity.node_id.as_str())
            && now.duration_since(*previous)
                < Duration::from_secs(DEFAULT_HISTORY_WRITE_INTERVAL_SECS)
        {
            return;
        }

        let Some(point) = build_point(status) else {
            return;
        };
        let node_id = point.node_id.clone();

        // try_send 在 channel 满时立即失败,这里宁可丢一条样本
        // 也不要让 WS 处理路径被反压;丢弃由 dropped_writes 计数提示运维。
        match try_enqueue(&tx, point) {
            Ok(()) => {
                throttle.insert(node_id, now);
            }
            Err(QueueSendError::Full) => {
                let dropped_total = record_dropped_write(&self.dropped_writes);
                warn!(
                    capacity = HISTORY_CHANNEL_CAPACITY,
                    dropped_total, "history writer queue full; dropping write"
                );
            }
            Err(QueueSendError::Closed) => {
                // Writer 已退出 — 标记 store 整体不可用,后续 record_status 会快速 return。
                self.available.store(false, Ordering::Relaxed);
            }
        }
    }

    /// 关停:drop sender → writer task 自动 drain 残留 batch 后退出,
    /// 然后 await 它结束。在 `run_server` 的 shutdown 阶段调用,
    /// 保证 SIGTERM 时已经被 enqueue 的样本不会随进程退出而丢失。
    pub async fn shutdown(&self) {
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
            warn!(error = ?error, "history writer task join failed during shutdown");
        }
        self.traffic.shutdown().await;
    }

    /// 按"过去 N 小时"窗口查询历史记录。
    pub async fn query_history(
        &self,
        node_id: &str,
        window_hours: u64,
        max_points: usize,
    ) -> HistoryResult<Vec<HistoryPoint>> {
        if !self.is_available() {
            return Ok(Vec::new());
        }

        let clamped_window_hours = window_hours.clamp(1, DEFAULT_HISTORY_RETENTION_HOURS);
        let clamped_max_points = max_points.max(60);
        let since =
            UtcTimestamp::now() - jiff::SignedDuration::from_hours(clamped_window_hours as i64);
        let until = UtcTimestamp::now();

        self.query_history_with_cache(node_id, since, until, clamped_max_points)
            .await
    }

    /// 按"任意时间区间"查询历史记录。超出保留期或反向区间会被自动裁剪。
    pub async fn query_history_range(
        &self,
        node_id: &str,
        start: UtcTimestamp,
        end: UtcTimestamp,
        max_points: usize,
    ) -> HistoryResult<Vec<HistoryPoint>> {
        if !self.is_available() {
            return Ok(Vec::new());
        }

        let now = UtcTimestamp::now();
        let retention_floor =
            now - jiff::SignedDuration::from_hours(DEFAULT_HISTORY_RETENTION_HOURS as i64);
        let clamped_start = start.max(retention_floor);
        let clamped_end = end.min(now);
        if clamped_end <= clamped_start {
            return Ok(Vec::new());
        }

        let clamped_max_points = max_points.max(60);

        self.query_history_with_cache(node_id, clamped_start, clamped_end, clamped_max_points)
            .await
    }

    /// 带缓存的查询逻辑:检查缓存 → 缓存命中直接返回 → 缓存未命中执行查询并写入缓存。
    async fn query_history_with_cache(
        &self,
        node_id: &str,
        since: UtcTimestamp,
        until: UtcTimestamp,
        max_points: usize,
    ) -> HistoryResult<Vec<HistoryPoint>> {
        let cache_key = CacheKey::new(node_id, since.timestamp(), until.timestamp(), max_points);

        // 先尝试从缓存读取（parking_lot::Mutex 是同步的，不需要 await）
        if let Some(points) = self.cached_query(&cache_key) {
            return Ok(points);
        }

        // 缓存未命中或已过期,执行实际查询
        let db_path = Arc::clone(&self.db_path);
        let node_id = node_id.to_string();
        let sqlite_busy_timeout_secs = self.sqlite_busy_timeout_secs;
        let history_read_cache_kib = self.history_read_cache_kib;
        let query_permit = self.acquire_query_permit().await?;
        if let Some(points) = self.cached_query(&cache_key) {
            return Ok(points);
        }
        #[cfg(test)]
        let query_probe = self.query_probe.clone();

        let (points, query_permit) = tokio::task::spawn_blocking(move || -> HistoryResult<_> {
            let query_permit = query_permit;
            #[cfg(test)]
            let _query_probe_guard = query_probe.as_ref().map(HistoryQueryProbe::enter);
            let connection = open_read_connection(
                db_path.as_ref(),
                sqlite_busy_timeout_secs,
                history_read_cache_kib,
            )
            .map_err(HistoryError::Query)?;
            let points = query_history_between(&connection, &node_id, since, until, max_points)
                .map_err(HistoryError::from)?;
            Ok((points, query_permit))
        })
        .await
        .map_err(|error| {
            HistoryError::TaskFailed(anyhow!("history range query task failed: {error}"))
        })??;

        // 写入缓存（只缓存非空结果，避免测试场景中缓存"数据还没写入"的空快照）
        if !points.is_empty() {
            let mut cache = self.query_cache.lock();
            cache.insert(cache_key, points.clone(), Instant::now());
        }
        drop(query_permit);

        Ok(points)
    }

    /// 清理已经不在注册表中的节点节流状态,避免长期运行时条目只增不减。
    pub async fn forget_missing(&self, live_node_ids: &[String]) -> usize {
        let live_node_ids: HashSet<&str> = live_node_ids.iter().map(String::as_str).collect();
        let mut guard = self.last_written_at.lock().await;
        let before = guard.len();
        guard.retain(|node_id, _| live_node_ids.contains(node_id.as_str()));
        before.saturating_sub(guard.len())
    }
}

#[cfg(test)]
mod tests;
