//! 基于系统调用封装的 macOS 指标聚合模块。

use std::collections::HashSet;
use std::ffi::CStr;
use std::mem;
use std::ptr;
use std::time::Instant;

use anyhow::{Result, anyhow};
use nodelite_proto::{DiskUsage, LoadAverage, MemoryUsage, percentage};
use tracing::warn;

use super::super::shared::{
    CpuSample, NetworkMetrics, NetworkSample, NetworkTotals, compute_network_metrics,
};
use super::syscall;

#[derive(Debug, Clone)]
pub(super) struct ObservedNetworkSample {
    pub(super) sample: NetworkSample,
    pub(super) signature: NetworkInterfaceSignature,
}

#[derive(Debug, Clone)]
pub(super) struct NetworkReading {
    pub(super) totals: NetworkTotals,
    pub(super) signature: NetworkInterfaceSignature,
}

/// macOS 的完整接口列表来自 `NET_RT_IFLIST2`,返回体会随 VPN/虚拟网卡变化。
/// 稳态下只保留 up/non-loopback 的 index,后续每轮用 `IFMIB_IFDATA` 轻量读取计数。
#[derive(Debug, Default)]
pub(super) struct NetworkInterfaceCache {
    pub(super) list_len: Option<usize>,
    pub(super) indices: Vec<u16>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct NetworkInterfaceSignature(Vec<String>);

impl NetworkInterfaceSignature {
    pub(super) fn from_indices(indices: &[u16]) -> Self {
        let mut parts = indices
            .iter()
            .map(|index| format!("idx:{index}"))
            .collect::<Vec<_>>();
        parts.sort();
        Self(parts)
    }

    fn from_names(mut names: Vec<String>) -> Self {
        names.sort();
        Self(
            names
                .into_iter()
                .map(|name| format!("name:{name}"))
                .collect(),
        )
    }
}

pub(super) fn collect_cpu_sample() -> Result<CpuSample> {
    syscall::collect_cpu_sample()
}

pub(super) fn collect_load_average() -> Result<LoadAverage> {
    syscall::collect_load_average()
}

pub(super) fn collect_memory_usage() -> Result<MemoryUsage> {
    let memory = syscall::read_memory_statistics()?;
    let total_bytes = memory.total_bytes;
    let available_bytes =
        compute_available_memory_bytes(&memory.stats, memory.page_size, total_bytes);
    let used_bytes = total_bytes.saturating_sub(available_bytes);
    let (swap_total_bytes, swap_used_bytes) = syscall::read_swap_usage().unwrap_or((0, 0));

    Ok(MemoryUsage {
        total_bytes,
        used_bytes,
        available_bytes,
        swap_total_bytes,
        swap_used_bytes,
    })
}

/// 近似"可立即回收或可直接分配"的 RAM。
///
/// macOS 的 compressor 页本身并不是空闲页,但把它从 `inactive` 再减一次会把
/// 常见桌面负载下的 available 误压到 0,因此这里采用更保守、也更贴近 `vm_stat`
/// 直觉的估算:`free + inactive + purgeable`。
pub(super) fn compute_available_memory_bytes(
    stats: &libc::vm_statistics64,
    page_size: u64,
    total_bytes: u64,
) -> u64 {
    u64::from(stats.free_count)
        .saturating_add(u64::from(stats.inactive_count))
        .saturating_add(u64::from(stats.purgeable_count))
        .saturating_mul(page_size)
        .min(total_bytes)
}

pub(super) fn collect_disks(ignored_filesystems: &[String]) -> Result<Vec<DiskUsage>> {
    let mounts = syscall::mounted_filesystems()?;
    let mut seen_mounts = HashSet::new();
    let mut disks = Vec::new();

    for mount in &mounts {
        let device = syscall::c_chars_to_string(&mount.f_mntfromname)?;
        let mount_point = syscall::c_chars_to_string(&mount.f_mntonname)?;
        let fs_type = syscall::c_chars_to_string(&mount.f_fstypename)?;
        if ignored_filesystems.contains(&fs_type)
            || ignored_mount_point(&mount_point)
            || !seen_mounts.insert(mount_point.clone())
        {
            continue;
        }

        let block_size = u64::from(mount.f_bsize);
        let total_bytes = mount.f_blocks.saturating_mul(block_size);
        if total_bytes == 0 {
            continue;
        }
        let available_bytes = mount.f_bavail.saturating_mul(block_size);
        let used_bytes = total_bytes.saturating_sub(available_bytes);

        disks.push(DiskUsage {
            device,
            mount_point,
            fs_type,
            total_bytes,
            available_bytes,
            used_bytes,
            used_percent: percentage(used_bytes, total_bytes),
        });
    }

    disks.sort_by(|left, right| left.mount_point.cmp(&right.mount_point));
    Ok(disks)
}

fn ignored_mount_point(mount_point: &str) -> bool {
    matches!(
        mount_point,
        "/System/Volumes/Hardware"
            | "/System/Volumes/iSCPreboot"
            | "/System/Volumes/Preboot"
            | "/System/Volumes/Update"
            | "/System/Volumes/xarts"
    )
}

pub(super) fn collect_network_totals(cache: &mut NetworkInterfaceCache) -> Result<NetworkReading> {
    collect_network_totals_via_sysctl(cache).or_else(|error| {
        warn!(
            error = ?error,
            "failed to read macOS network counters via sysctl; falling back to getifaddrs",
        );
        cache.clear();
        collect_network_totals_via_ifaddrs()
    })
}

pub(super) fn compute_network_metrics_if_same_interfaces(
    previous: &ObservedNetworkSample,
    observed_at: Instant,
    current: NetworkTotals,
    current_signature: &NetworkInterfaceSignature,
) -> NetworkMetrics {
    if &previous.signature != current_signature {
        return NetworkMetrics::default();
    }
    compute_network_metrics(previous.sample, observed_at, current)
}

/// 优先用缓存接口 index + `IFMIB_IFDATA` 读取 64-bit 网卡计数。
/// 接口列表长度变化时再重读完整 `NET_RT_IFLIST2` buffer,刷新缓存。
fn collect_network_totals_via_sysctl(cache: &mut NetworkInterfaceCache) -> Result<NetworkReading> {
    let len = syscall::network_iflist2_len()?;

    if cache.can_sample_cached_indices(len) {
        match collect_cached_network_totals(cache) {
            Ok(totals) => {
                return Ok(NetworkReading {
                    totals,
                    signature: NetworkInterfaceSignature::from_indices(&cache.indices),
                });
            }
            Err(error) => {
                warn!(
                    error = ?error,
                    "failed to read cached macOS interface counters; refreshing interface list",
                );
                cache.clear();
            }
        }
    }

    let (mut totals, indices) = collect_network_totals_and_indices_via_iflist2(len)?;
    totals.tx_dropped_packets = collect_tx_dropped_packets(&indices);
    let signature = NetworkInterfaceSignature::from_indices(&indices);
    cache.list_len = Some(len);
    cache.indices = indices;
    Ok(NetworkReading { totals, signature })
}

fn collect_tx_dropped_packets(indices: &[u16]) -> Option<u64> {
    if indices.is_empty() {
        return None;
    }

    let counters = indices.iter().map(|index| {
        let data = syscall::collect_interface_data(*index)?;
        if data.ifmd_flags & libc::IFF_LOOPBACK as libc::c_uint != 0
            || data.ifmd_flags & libc::IFF_UP as libc::c_uint == 0
        {
            return Err(anyhow!(
                "interface {index} changed flags while reading transmit drops"
            ));
        }
        Ok(data.ifmd_snd_drops)
    });
    match sum_tx_drop_counters(counters) {
        Ok(total) => Some(total),
        Err(error) => {
            warn!(error = ?error, "failed to read macOS transmit drop counters");
            None
        }
    }
}

pub(super) fn sum_tx_drop_counters(
    counters: impl IntoIterator<Item = Result<libc::c_uint>>,
) -> Result<u64> {
    counters.into_iter().try_fold(0_u64, |total, counter| {
        Ok(total.saturating_add(u64::from(counter?)))
    })
}

fn collect_network_totals_and_indices_via_iflist2(len: usize) -> Result<(NetworkTotals, Vec<u16>)> {
    let buffer = syscall::read_network_iflist2(len)?;
    Ok(parse_network_totals_and_indices_from_iflist2(&buffer))
}

pub(super) fn parse_network_totals_and_indices_from_iflist2(
    buffer: &[u8],
) -> (NetworkTotals, Vec<u16>) {
    let mut seen_indices = HashSet::new();
    let mut indices = Vec::new();
    let mut rx_bytes = 0_u64;
    let mut tx_bytes = 0_u64;
    let mut rx_packets = 0_u64;
    let mut tx_packets = 0_u64;
    let mut rx_dropped_packets = 0_u64;
    let mut next = buffer.as_ptr();
    // SAFETY: `next` 指向 `buffer` 的首地址；偏移 `buffer.len()` 得到该切片的合法尾后指针。
    let end = unsafe { next.add(buffer.len()) };

    while next < end {
        let remaining = (end as usize).saturating_sub(next as usize);
        if remaining < mem::size_of::<libc::if_msghdr>() {
            break;
        }
        // SAFETY: 剩余字节数已检查足够包含完整消息头。
        // `NET_RT_IFLIST2` 缓冲区为字节流，使用非对齐读取 `read_unaligned`。
        let ifm = unsafe { ptr::read_unaligned(next.cast::<libc::if_msghdr>()) };
        let message_len = ifm.ifm_msglen as usize;
        if message_len == 0 || message_len > remaining {
            break;
        }

        if ifm.ifm_type == libc::RTM_IFINFO2 as u8 {
            if message_len < mem::size_of::<libc::if_msghdr2>() {
                break;
            }
            // SAFETY: 消息长度已验证足够容纳 `if_msghdr2`，且前置检查保证读取边界在 `buffer` 内。
            let ifm2 = unsafe { ptr::read_unaligned(next.cast::<libc::if_msghdr2>()) };
            let flags = ifm2.ifm_flags;
            let index = ifm2.ifm_index;
            if flags & libc::IFF_LOOPBACK == 0
                && flags & libc::IFF_UP != 0
                && seen_indices.insert(index)
            {
                indices.push(index);
                let data = ifm2.ifm_data;
                rx_bytes = rx_bytes.saturating_add(data.ifi_ibytes);
                tx_bytes = tx_bytes.saturating_add(data.ifi_obytes);
                rx_packets = rx_packets.saturating_add(data.ifi_ipackets);
                tx_packets = tx_packets.saturating_add(data.ifi_opackets);
                rx_dropped_packets = rx_dropped_packets.saturating_add(data.ifi_iqdrops);
            }
        }

        // SAFETY: `message_len` 非零且不超过剩余字节，步进后的指针始终位于同一 buffer 内或恰好到达 `end`。
        next = unsafe { next.add(message_len) };
    }

    (
        NetworkTotals {
            rx_bytes,
            tx_bytes,
            rx_packets,
            tx_packets,
            rx_dropped_packets,
            tx_dropped_packets: None,
        },
        indices,
    )
}

fn collect_cached_network_totals(cache: &NetworkInterfaceCache) -> Result<NetworkTotals> {
    let mut rx_bytes = 0_u64;
    let mut tx_bytes = 0_u64;
    let mut rx_packets = 0_u64;
    let mut tx_packets = 0_u64;
    let mut rx_dropped_packets = 0_u64;
    let mut tx_dropped_packets = 0_u64;
    for index in &cache.indices {
        let data = syscall::collect_interface_data(*index)?;
        if data.ifmd_flags & libc::IFF_LOOPBACK as libc::c_uint != 0
            || data.ifmd_flags & libc::IFF_UP as libc::c_uint == 0
        {
            return Err(anyhow!("cached interface {index} changed flags"));
        }
        rx_bytes = rx_bytes.saturating_add(data.ifmd_data.ifi_ibytes);
        tx_bytes = tx_bytes.saturating_add(data.ifmd_data.ifi_obytes);
        rx_packets = rx_packets.saturating_add(data.ifmd_data.ifi_ipackets);
        tx_packets = tx_packets.saturating_add(data.ifmd_data.ifi_opackets);
        rx_dropped_packets = rx_dropped_packets.saturating_add(data.ifmd_data.ifi_iqdrops);
        tx_dropped_packets = tx_dropped_packets.saturating_add(u64::from(data.ifmd_snd_drops));
    }
    Ok(NetworkTotals {
        rx_bytes,
        tx_bytes,
        rx_packets,
        tx_packets,
        rx_dropped_packets,
        tx_dropped_packets: Some(tx_dropped_packets),
    })
}

impl NetworkInterfaceCache {
    pub(super) fn can_sample_cached_indices(&self, current_list_len: usize) -> bool {
        self.list_len == Some(current_list_len) && !self.indices.is_empty()
    }

    pub(super) fn clear(&mut self) {
        self.list_len = None;
        self.indices.clear();
    }
}

fn collect_network_totals_via_ifaddrs() -> Result<NetworkReading> {
    let addrs = syscall::get_ifaddrs()?;

    let mut seen_names = HashSet::new();
    let mut sampled_names = Vec::new();
    let mut rx_bytes = 0_u64;
    let mut tx_bytes = 0_u64;
    let mut rx_packets = 0_u64;
    let mut tx_packets = 0_u64;
    let mut rx_dropped_packets = 0_u64;
    let mut current = addrs.as_ptr();
    while !current.is_null() {
        // SAFETY: `current` 起始于 `getifaddrs` 返回的链表头，沿着 `ifa_next` 步进，
        // `addrs` 的生命周期确保整个链表内存有效。
        let iface = unsafe { &*current };
        let address_family = if iface.ifa_addr.is_null() {
            None
        } else {
            // SAFETY: `ifa_addr` 已校验非空，属于受 `addrs` 保护的有效 `getifaddrs` 节点。
            Some(unsafe { (*iface.ifa_addr).sa_family as i32 })
        };
        if !iface.ifa_addr.is_null()
            && address_family == Some(libc::AF_LINK)
            && iface.ifa_flags & libc::IFF_LOOPBACK as u32 == 0
            && iface.ifa_flags & libc::IFF_UP as u32 != 0
            && !iface.ifa_data.is_null()
        {
            // SAFETY: macOS `getifaddrs` 在链表生命周期内提供以 NUL 结尾的有效 `ifa_name` 接口名。
            let name = unsafe { CStr::from_ptr(iface.ifa_name) }
                .to_string_lossy()
                .into_owned();
            if seen_names.insert(name.clone()) {
                sampled_names.push(name);
                // SAFETY: 针对非空 `ifa_data` 的 AF_LINK 条目，macOS 存储了该接口的有效 `if_data` 计数块。
                let data = unsafe { &*(iface.ifa_data as *const libc::if_data) };
                rx_bytes = rx_bytes.saturating_add(u64::from(data.ifi_ibytes));
                tx_bytes = tx_bytes.saturating_add(u64::from(data.ifi_obytes));
                rx_packets = rx_packets.saturating_add(u64::from(data.ifi_ipackets));
                tx_packets = tx_packets.saturating_add(u64::from(data.ifi_opackets));
                rx_dropped_packets = rx_dropped_packets.saturating_add(u64::from(data.ifi_iqdrops));
            }
        }
        current = iface.ifa_next;
    }

    Ok(NetworkReading {
        totals: NetworkTotals {
            rx_bytes,
            tx_bytes,
            rx_packets,
            tx_packets,
            rx_dropped_packets,
            tx_dropped_packets: None,
        },
        signature: NetworkInterfaceSignature::from_names(sampled_names),
    })
}
