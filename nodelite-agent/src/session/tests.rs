//! Reconnect and buffered log regressions.

use std::collections::HashSet;
use std::path::Path;
use std::time::Duration;

use anyhow::Context;
use futures::{SinkExt, StreamExt};
use nodelite_proto::{
    AgentConfig, NodeIdentity, NoticeLevel, ServerNoticeCode, ServerNoticeMessage, WireMessage,
};
use tokio::net::TcpListener;
use tokio::sync::oneshot;
use tokio_tungstenite::{accept_async, tungstenite::Message};

use crate::collector::new_collector;

use super::{
    AgentLogBuffer, MAX_PENDING_AGENT_LOGS, SessionError, reconnect_delay, retry_log_message,
    run_session, server_notice_reports_token_expired, token_expired_reconnect_delay,
};

fn test_agent_config(server: String) -> AgentConfig {
    AgentConfig {
        node_id: "audit-node".to_string(),
        node_label: "Audit Node".to_string(),
        server,
        token: "synthetic-agent-token".to_string(),
        report_interval_secs: 60,
        ignored_filesystems: vec![],
        hostname_override: None,
        tags: vec![],
        connect_timeout_secs: 1,
        auth_timeout_secs: 1,
        send_timeout_secs: 1,
        inbound_timeout_secs: 1,
        max_incoming_message_bytes: 64 * 1024,
        insecure_transport_warn_interval_secs: 900,
    }
}

fn test_identity() -> NodeIdentity {
    NodeIdentity {
        node_id: "audit-node".to_string(),
        node_label: "Audit Node".to_string(),
        hostname: "audit-host".to_string(),
        os: "test".to_string(),
        kernel_version: None,
        cpu_model: None,
        cpu_cores: 1,
        agent_version: "test".to_string(),
        boot_time: None,
        tags: vec![],
    }
}

#[test]
fn reconnect_delay_is_within_jitter_window_and_disperses() {
    let cases: &[(u32, u64, u64)] = &[
        (0, 1, 5),
        (1, 2, 10),
        (2, 5, 20),
        (3, 10, 40),
        (4, 15, 60),
        (5, 30, 120),
        (1024, 30, 120),
    ];
    for &(attempt, floor_secs, ceiling_secs) in cases {
        let lower = Duration::from_secs(floor_secs);
        let upper = Duration::from_secs(ceiling_secs);
        let mut samples: HashSet<u128> = HashSet::new();
        for _ in 0..32 {
            let delay = reconnect_delay(attempt);
            assert!(
                delay >= lower && delay <= upper,
                "attempt {attempt}: {delay:?} not in [{lower:?}, {upper:?}]",
            );
            samples.insert(delay.as_millis());
        }
        assert!(
            samples.len() > 1,
            "attempt {attempt}: 32 samples all identical, jitter not active",
        );
    }
}

#[test]
fn token_expired_reconnect_delay_uses_short_probes_before_long_sleep() {
    let cases = [
        (0, Duration::from_secs(30)),
        (1, Duration::from_secs(120)),
        (2, Duration::from_secs(300)),
        (3, Duration::from_secs(3600)),
        (1024, Duration::from_secs(3600)),
    ];
    for (attempt, expected) in cases {
        assert_eq!(token_expired_reconnect_delay(attempt), expected);
    }
}

#[test]
fn retry_log_message_distinguishes_confirmed_token_expiry() {
    let token_error = SessionError {
        established_session: false,
        token_expired: true,
        source: anyhow::anyhow!("agent token expired"),
    };
    let short_message = retry_log_message(
        &token_error,
        "agent token expired",
        Duration::from_secs(30),
        0,
    );
    assert!(short_message.contains("confirmed token expiry"));
    assert!(short_message.contains("probing for a rotated token"));

    let long_message = retry_log_message(
        &token_error,
        "agent token expired",
        Duration::from_secs(3600),
        3,
    );
    assert!(long_message.contains("operator token rotation likely required"));

    let refresh_error = SessionError {
        established_session: true,
        token_expired: false,
        source: anyhow::anyhow!("failed to send token refresh response"),
    };
    let refresh_message = retry_log_message(
        &refresh_error,
        "failed to send token refresh response",
        Duration::from_secs(5),
        0,
    );
    assert!(refresh_message.contains("session ended after authentication"));
    assert!(!refresh_message.contains("confirmed token expiry"));
}

#[test]
fn token_expiry_notice_prefers_structured_code() {
    assert!(server_notice_reports_token_expired(
        NoticeLevel::Error,
        Some(ServerNoticeCode::TokenExpired),
        "localized operator-facing message",
    ));
    assert!(!server_notice_reports_token_expired(
        NoticeLevel::Error,
        Some(ServerNoticeCode::Unauthorized),
        "token expired",
    ));
    assert!(server_notice_reports_token_expired(
        NoticeLevel::Error,
        None,
        "token expired; rotate it",
    ));
    assert!(!server_notice_reports_token_expired(
        NoticeLevel::Warn,
        Some(ServerNoticeCode::TokenExpired),
        "token expired",
    ));
}

#[test]
fn agent_log_buffer_keeps_recent_entries() {
    let mut buffer = AgentLogBuffer::default();
    for index in 0..(MAX_PENDING_AGENT_LOGS + 4) {
        buffer.push(NoticeLevel::Info, format!("entry-{index}"));
    }
    let batch = buffer.peek_batch();
    assert_eq!(batch.len(), 32);
    assert_eq!(
        buffer.entries.front().map(|entry| entry.message.as_str()),
        Some("entry-4")
    );
}

#[test]
fn agent_log_buffer_trims_existing_overflow_in_one_pass() {
    let mut buffer = AgentLogBuffer::default();
    for index in 0..(MAX_PENDING_AGENT_LOGS * 4) {
        buffer.entries.push_back(nodelite_proto::AgentLogEntry {
            occurred_at: "2026-05-23T00:00:00Z".to_string(),
            level: NoticeLevel::Info,
            message: format!("entry-{index}"),
        });
    }

    buffer.push(NoticeLevel::Warn, "after-overflow");

    assert_eq!(buffer.entries.len(), MAX_PENDING_AGENT_LOGS);
    assert_eq!(
        buffer.entries.front().map(|entry| entry.message.as_str()),
        Some("entry-769")
    );
    assert_eq!(
        buffer.entries.back().map(|entry| entry.message.as_str()),
        Some("after-overflow")
    );
}

#[tokio::test]
async fn session_connection_timeout_redacts_server_url_from_error_and_retry_log()
-> anyhow::Result<()> {
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let address = listener.local_addr()?;
    let (release_tx, release_rx) = oneshot::channel();
    let peer = tokio::spawn(async move {
        let (stream, _) = listener.accept().await?;
        let _stream = stream;
        let _ = release_rx.await;
        Ok::<_, anyhow::Error>(())
    });
    let mut config = test_agent_config(format!(
        "ws://{address}/private-path?token=audit-marker#audit-fragment"
    ));
    let mut collector = new_collector();
    let mut logs = AgentLogBuffer::default();

    let error = run_session(
        &mut config,
        &mut collector,
        &test_identity(),
        Path::new("."),
        &mut logs,
    )
    .await
    .expect_err("a peer that never completes the WebSocket handshake must time out");
    let _ = release_tx.send(());
    peer.await??;

    assert!(error.to_string().contains("timed out connecting"));
    let retry = retry_log_message(&error, &error.source.to_string(), Duration::from_secs(1), 0);
    for text in std::iter::once(error.to_string())
        .chain(std::iter::once(retry))
        .chain(logs.entries.iter().map(|entry| entry.message.clone()))
    {
        for marker in ["private-path", "audit-marker", "audit-fragment"] {
            assert!(!text.contains(marker), "{marker} leaked in {text}");
        }
    }
    assert_eq!(logs.entries.len(), 1);
    assert!(
        logs.entries[0]
            .message
            .contains(&format!("ws://{address}/"))
    );
    Ok(())
}

#[tokio::test]
async fn authenticated_session_log_redacts_server_url_query() -> anyhow::Result<()> {
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let address = listener.local_addr()?;
    let peer = tokio::spawn(async move {
        let (stream, _) = listener.accept().await?;
        let mut socket = accept_async(stream).await?;
        let hello = socket.next().await.context("Agent Hello")??;
        let Message::Text(hello) = hello else {
            anyhow::bail!("Agent Hello must be text")
        };
        anyhow::ensure!(matches!(
            serde_json::from_str::<WireMessage>(&hello)?,
            WireMessage::Hello(_)
        ));
        let notice = WireMessage::ServerNotice(ServerNoticeMessage {
            level: NoticeLevel::Info,
            code: None,
            message: "authenticated".to_string(),
        });
        socket
            .send(Message::Text(serde_json::to_string(&notice)?.into()))
            .await?;
        loop {
            let frame = socket.next().await.context("Agent logs")??;
            let Message::Text(text) = frame else {
                continue;
            };
            if let WireMessage::AgentLogs(logs) = serde_json::from_str(&text)?
                && !logs.entries.is_empty()
            {
                socket.close(None).await?;
                return Ok::<_, anyhow::Error>(logs.entries);
            }
        }
    });
    let mut config = test_agent_config(format!(
        "ws://{address}/private-path?token=audit-marker#audit-fragment"
    ));
    let mut collector = new_collector();
    let mut logs = AgentLogBuffer::default();

    let _ = run_session(
        &mut config,
        &mut collector,
        &test_identity(),
        Path::new("."),
        &mut logs,
    )
    .await
    .expect_err("the test server closes after authenticating");
    let agent_logs = peer.await??;

    let messages = agent_logs
        .iter()
        .map(|entry| entry.message.as_str())
        .collect::<Vec<_>>();
    assert!(
        messages
            .iter()
            .any(|message| message.starts_with("connecting to "))
    );
    assert!(
        messages
            .iter()
            .any(|message| message.starts_with("authenticated with "))
    );
    for message in messages {
        for marker in ["private-path", "audit-marker", "audit-fragment"] {
            assert!(!message.contains(marker), "{marker} leaked in {message}");
        }
        assert!(message.contains(&format!("ws://{address}/")));
    }
    Ok(())
}
