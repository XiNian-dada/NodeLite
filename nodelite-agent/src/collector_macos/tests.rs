//! macOS 指标采集与系统属性解析测试模块。

use std::mem;
use std::ptr;
use std::time::{Duration, Instant};

use super::super::shared::{NetworkSample, NetworkTotals, compute_network_metrics};
use super::held_network_totals;
use super::identity::{extract_plist_value, parse_os_name_from_plist};
use super::metrics::{
    NetworkInterfaceCache, NetworkInterfaceSignature, ObservedNetworkSample,
    compute_available_memory_bytes, compute_network_metrics_if_same_interfaces,
    parse_network_totals_and_indices_from_iflist2, sum_tx_drop_counters,
};

#[test]
fn sums_nonzero_ifmib_transmit_drop_counters() {
    assert_eq!(
        sum_tx_drop_counters([Ok(3), Ok(7)]).expect("valid IFMIB counters should sum"),
        10
    );
    assert!(
        sum_tx_drop_counters([Ok(3), Err(anyhow::anyhow!("synthetic IFMIB failure"))]).is_err()
    );
}

#[test]
fn extracts_plist_string_value() {
    let content = r#"
        <plist version="1.0">
          <dict>
            <key>ProductName</key>
            <string>macOS</string>
            <key>ProductVersion</key>
            <string>15.5</string>
          </dict>
        </plist>
    "#;
    assert_eq!(
        extract_plist_value(content, "ProductName").as_deref(),
        Some("macOS")
    );
    assert_eq!(
        extract_plist_value(content, "ProductVersion").as_deref(),
        Some("15.5")
    );
}

#[test]
fn parses_os_name_from_system_version_plist() {
    let content = r#"
        <plist version="1.0">
          <dict>
            <key>ProductName</key>
            <string>macOS</string>
            <key>ProductVersion</key>
            <string>15.5</string>
          </dict>
        </plist>
    "#;

    assert_eq!(
        parse_os_name_from_plist(content).expect("plist should parse"),
        "macOS 15.5"
    );
}

#[test]
fn rejects_plist_without_product_fields() {
    let content = r#"
        <plist version="1.0">
          <dict>
            <key>BuildVersion</key>
            <string>24F74</string>
          </dict>
        </plist>
    "#;

    let error = parse_os_name_from_plist(content).expect_err("plist should be rejected");
    assert!(
        error
            .to_string()
            .contains("ProductName/ProductVersion missing from SystemVersion.plist")
    );
}

#[test]
fn computes_network_rates_from_deltas() {
    let previous = NetworkSample {
        observed_at: Instant::now() - Duration::from_secs(2),
        rx_bytes: 100,
        tx_bytes: 40,
        rx_packets: 10,
        tx_packets: 4,
        rx_dropped_packets: 0,
        tx_dropped_packets: Some(0),
    };
    let current = NetworkTotals {
        rx_bytes: 220,
        tx_bytes: 100,
        rx_packets: 22,
        tx_packets: 10,
        rx_dropped_packets: 0,
        tx_dropped_packets: Some(0),
    };
    let metrics = compute_network_metrics(previous, Instant::now(), current);
    assert!(metrics.rx_bytes_per_sec.expect("rx rate should be present") > 50.0);
    assert!(metrics.tx_bytes_per_sec.expect("tx rate should be present") > 20.0);
}

#[test]
fn skips_network_metrics_when_interface_signature_changes() {
    let previous = ObservedNetworkSample {
        sample: NetworkSample {
            observed_at: Instant::now() - Duration::from_secs(2),
            rx_bytes: 100,
            tx_bytes: 40,
            rx_packets: 10,
            tx_packets: 4,
            rx_dropped_packets: 0,
            tx_dropped_packets: Some(0),
        },
        signature: NetworkInterfaceSignature::from_indices(&[4]),
    };
    let current = NetworkTotals {
        rx_bytes: 10_000_000_000,
        tx_bytes: 4_000_000_000,
        rx_packets: 10_000,
        tx_packets: 4_000,
        rx_dropped_packets: 10,
        tx_dropped_packets: Some(0),
    };

    let metrics = compute_network_metrics_if_same_interfaces(
        &previous,
        Instant::now(),
        current,
        &NetworkInterfaceSignature::from_indices(&[4, 5]),
    );

    assert_eq!(metrics.rx_bytes_per_sec, None);
    assert_eq!(metrics.tx_bytes_per_sec, None);
    assert_eq!(metrics.packet_loss_percent, None);
}

#[test]
fn network_interface_signature_order_is_stable() {
    assert_eq!(
        NetworkInterfaceSignature::from_indices(&[5, 4]),
        NetworkInterfaceSignature::from_indices(&[4, 5]),
    );
    assert_ne!(
        NetworkInterfaceSignature::from_indices(&[4]),
        NetworkInterfaceSignature::from_indices(&[4, 5]),
    );
}

#[test]
fn network_interface_cache_only_matches_same_non_empty_list() {
    let mut cache = NetworkInterfaceCache {
        list_len: Some(4096),
        indices: vec![4, 5],
    };

    assert!(cache.can_sample_cached_indices(4096));
    assert!(!cache.can_sample_cached_indices(4097));

    cache.clear();
    assert!(!cache.can_sample_cached_indices(4096));
    assert!(cache.indices.is_empty());
}

#[test]
fn iflist2_parser_ignores_truncated_headers() {
    let buffer = vec![0_u8; mem::size_of::<libc::if_msghdr>().saturating_sub(1)];
    let (totals, indices) = parse_network_totals_and_indices_from_iflist2(&buffer);

    assert_eq!(totals.rx_bytes, 0);
    assert_eq!(totals.tx_bytes, 0);
    assert_eq!(totals.tx_dropped_packets, None);
    assert!(indices.is_empty());
}

#[test]
fn iflist2_parser_stops_on_overlong_messages() {
    let mut buffer = vec![0_u8; mem::size_of::<libc::if_msghdr>()];
    // SAFETY: if_msghdr 是用于构造测试字节固件的纯 C 结构体，零值后按需填充字段。
    let mut header = unsafe { mem::zeroed::<libc::if_msghdr>() };
    header.ifm_msglen = (buffer.len() + 1) as _;
    header.ifm_type = libc::RTM_IFINFO2 as _;
    // SAFETY: buffer 拥有足够容纳单个 header 的容量，write_unaligned 符合解析器的字节流假设。
    unsafe {
        ptr::write_unaligned(buffer.as_mut_ptr().cast::<libc::if_msghdr>(), header);
    }

    let (totals, indices) = parse_network_totals_and_indices_from_iflist2(&buffer);

    assert_eq!(totals.rx_packets, 0);
    assert_eq!(totals.tx_packets, 0);
    assert!(indices.is_empty());
}

#[test]
fn available_memory_does_not_underflow_when_compressor_is_large() {
    // SAFETY: vm_statistics64 为纯 C 统计结构体，本测试仅赋值 compute_available_memory_bytes 所需字段。
    let mut stats = unsafe { std::mem::zeroed::<libc::vm_statistics64>() };
    stats.free_count = 5_431;
    stats.inactive_count = 520_105;
    stats.purgeable_count = 18_475;
    stats.compressor_page_count = 786_007;

    let available = compute_available_memory_bytes(&stats, 16_384, 34_359_738_368);
    assert!(available > 0);
    assert!(available < 34_359_738_368);
}

#[test]
fn failed_network_read_holds_last_totals_instead_of_reporting_zero() {
    assert!(held_network_totals(None).is_none());
    let previous = ObservedNetworkSample {
        sample: NetworkSample {
            observed_at: Instant::now(),
            rx_bytes: 2_000_000,
            tx_bytes: 1_000_000,
            rx_packets: 20,
            tx_packets: 10,
            rx_dropped_packets: 2,
            tx_dropped_packets: Some(1),
        },
        signature: NetworkInterfaceSignature::from_indices(&[4]),
    };
    let held = held_network_totals(Some(&previous)).expect("previous totals should be held");
    assert_eq!(held.rx_bytes, 2_000_000);
    assert_eq!(held.tx_bytes, 1_000_000);
    assert_eq!(held.rx_packets, 20);
    assert_eq!(held.tx_dropped_packets, Some(1));
}

unsafe extern "C" {
    fn mach_port_get_refs(
        task: libc::mach_port_t,
        name: libc::mach_port_t,
        right: libc::c_uint,
        refs: *mut libc::c_uint,
    ) -> libc::kern_return_t;
}

fn host_port_send_refs() -> u32 {
    const MACH_PORT_RIGHT_SEND: libc::c_uint = 0;
    let host = super::syscall::HostPort::acquire();
    let mut refs = 0;
    // SAFETY: host 在调用期间有效，refs 是可写输出槽。
    let status = unsafe {
        mach_port_get_refs(
            #[allow(deprecated)]
            libc::mach_task_self(),
            host.raw(),
            MACH_PORT_RIGHT_SEND,
            &mut refs,
        )
    };
    assert_eq!(status, libc::KERN_SUCCESS, "mach_port_get_refs");
    refs
}

#[test]
fn repeated_collection_does_not_accumulate_host_port_send_rights() {
    const ITERATIONS: u32 = 200;
    let before = host_port_send_refs();
    for _ in 0..ITERATIONS {
        super::syscall::collect_cpu_sample().expect("cpu sample");
        super::syscall::read_memory_statistics().expect("memory statistics");
    }
    let after = host_port_send_refs();
    // Why: 并行测试可能短暂持有少量引用；泄漏时每轮会增加 2 个引用。
    assert!(
        after <= before + 8,
        "host port send refs grew from {before} to {after}"
    );
}

#[tokio::test(flavor = "current_thread")]
async fn cancelled_blocking_wait_preserves_cpu_delta_baseline() {
    use std::sync::mpsc;
    use std::time::Duration;

    use super::super::shared::CpuSample;

    let collector = super::super::new_collector();
    let previous = CpuSample {
        total: 100,
        idle: 40,
    };
    let expected = (previous.total, previous.idle);
    let (started_tx, started_rx) = tokio::sync::oneshot::channel();
    let (release_tx, release_rx) = mpsc::channel();

    let first = super::super::with_collector_blocking(&collector.state, move |state| {
        state.previous_cpu = Some(previous);
        let _ = started_tx.send(());
        release_rx
            .recv()
            .map_err(|error| anyhow::anyhow!("release first collection: {error}"))?;
        Ok(())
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

    let next = super::super::with_collector_blocking(&collector.state, |state| {
        Ok(state.previous_cpu.map(|sample| (sample.total, sample.idle)))
    });
    tokio::pin!(next);
    tokio::select! {
        result = &mut next => panic!("follow-up collection should wait for the active collector: {result:?}"),
        _ = tokio::time::sleep(Duration::from_millis(10)) => {}
    }

    release_tx
        .send(())
        .expect("release first blocking collection");
    assert_eq!(
        next.await.expect("follow-up collection should finish"),
        Some(expected)
    );
}
