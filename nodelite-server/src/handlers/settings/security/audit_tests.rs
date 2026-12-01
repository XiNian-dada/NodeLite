//! 管理变更审计的持久化与故障隔离回归测试。

use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use axum::http::{HeaderMap, StatusCode};
use nodelite_proto::ReadonlyAuthConfig;
use serde_json::json;

use super::{ChangePasswordRequest, change_readonly_password_inner};
use crate::audit::{AuditEventType, AuditQuery};
use crate::test_support::test_server_config;

async fn state_with_audit(label: &str) -> (crate::AppState, PathBuf) {
    let unique = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("system clock should be after the Unix epoch")
        .as_nanos();
    let root = std::env::temp_dir().join(format!("nodelite-settings-audit-{label}-{unique}"));
    std::fs::create_dir_all(&root).expect("temporary directory should be created");
    let registry_path = root.join("registry.json");
    let history_path = root.join("history.sqlite3");
    let snapshot_path = root.join("snapshot.json");
    let config_path = root.join("server.toml");
    let audit_path = root.join("audit.sqlite3");
    let mut config = test_server_config(
        "127.0.0.1:8080".parse().expect("test listen address"),
        "https://monitor.example.com".to_string(),
        registry_path.clone(),
        history_path.clone(),
        snapshot_path.clone(),
    );
    config.readonly_auth = Some(ReadonlyAuthConfig {
        username: "viewer".to_string(),
        password: "secret".to_string(),
        enable_2fa: false,
        totp_secret: None,
    });
    config.audit.enabled = true;
    config.audit.db_path = audit_path.clone();
    config.audit.log_successful_auth = false;
    config.audit.log_failed_auth = false;
    std::fs::write(
            &config_path,
            format!(
                "[server]\nlisten = \"127.0.0.1:8080\"\npublic_base_url = \"https://monitor.example.com\"\nnode_registry_path = {:?}\nhistory_db_path = {:?}\nsnapshot_path = {:?}\n\n[auth]\nusername = \"viewer\"\npassword = \"secret\"\nenable_2fa = false\n\n[audit]\nenabled = true\ndb_path = {:?}\n",
                registry_path.display().to_string(),
                history_path.display().to_string(),
                snapshot_path.display().to_string(),
                audit_path.display().to_string(),
            ),
        )
        .expect("server config should be written");
    let state = crate::AppState::test_fixture(config.into(), Arc::new(config_path))
        .await
        .expect("test state should initialize");
    (state, root)
}

fn password_request(new_password: &str) -> ChangePasswordRequest {
    ChangePasswordRequest {
        current_password: "secret".to_string(),
        new_password: new_password.to_string(),
    }
}

#[tokio::test]
async fn password_changes_persist_bounded_management_audit_without_credentials() {
    let (state, root) = state_with_audit("persist").await;
    let peer: SocketAddr = "198.51.100.20:43210".parse().expect("peer address");
    let rejected = change_readonly_password_inner(
        state.clone(),
        peer,
        HeaderMap::new(),
        password_request("weak"),
    )
    .await;
    assert_eq!(rejected.status(), StatusCode::BAD_REQUEST);

    let accepted = change_readonly_password_inner(
        state.clone(),
        peer,
        HeaderMap::new(),
        password_request("Str0ng#Passphrase!"),
    )
    .await;
    assert_eq!(accepted.status(), StatusCode::OK);

    let events = state
        .audit_log
        .query(AuditQuery {
            start: None,
            end: None,
            event_type: Some(AuditEventType::ManagementAction),
            success: None,
            limit: 10,
        })
        .await
        .expect("management events should be queryable");
    assert_eq!(events.len(), 2);
    assert!(events[0].success);
    assert!(!events[1].success);
    for event in events {
        assert_eq!(event.user.as_deref(), Some("viewer"));
        assert_eq!(event.details["target_type"], json!("account"));
        assert_eq!(event.details["target_id"], json!("readonly_auth"));
        assert_eq!(event.details["action"], json!("readonly_password_change"));
        let serialized = event.details.to_string();
        assert!(!serialized.contains("secret"));
        assert!(!serialized.contains("Str0ng#Passphrase!"));
        assert!(!serialized.contains("weak"));
    }
    assert_eq!(state.audit_log.dropped_writes(), 0);
    state.audit_log.shutdown().await;
    state.history.shutdown().await;
    std::fs::remove_dir_all(root).expect("temporary directory should be removed");
}

#[tokio::test]
async fn management_action_audit_failure_does_not_fail_password_change() {
    let (state, root) = state_with_audit("unavailable").await;
    let connection =
        rusqlite::Connection::open(root.join("audit.sqlite3")).expect("audit database should open");
    connection
        .execute_batch(
            "CREATE TRIGGER reject_management_events
                 BEFORE INSERT ON audit_log
                 WHEN NEW.event_type = 'management_action'
                 BEGIN SELECT RAISE(FAIL, 'injected audit write failure'); END;",
        )
        .expect("failure trigger should be installed");
    drop(connection);
    let peer: SocketAddr = "198.51.100.21:43210".parse().expect("peer address");
    let response = change_readonly_password_inner(
        state.clone(),
        peer,
        HeaderMap::new(),
        password_request("Str0ng#Passphrase!"),
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    let events = state
        .audit_log
        .query(AuditQuery {
            start: None,
            end: None,
            event_type: Some(AuditEventType::ManagementAction),
            success: None,
            limit: 10,
        })
        .await
        .expect("audit query should complete after the injected write failure");
    assert!(events.is_empty());
    assert_eq!(state.audit_log.write_failures(), 1);
    assert!(state.audit_log.write_degraded());
    state.audit_log.shutdown().await;
    state.history.shutdown().await;
    std::fs::remove_dir_all(root).expect("temporary directory should be removed");
}
