use std::net::{Ipv4Addr, SocketAddr, SocketAddrV4};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use axum::Router;
use axum::body::{Body, to_bytes};
use axum::http::{Request, Response, StatusCode, header};
use axum::middleware::{from_fn, from_fn_with_state};
use axum::routing::{delete, post};
use base64::Engine;
use nodelite_proto::timestamp::UtcTimestamp;
use serde_json::{Value, json};
use tokio::time::sleep;
use totp_lite::{Sha1, totp_custom};
use tower::ServiceExt;

use super::*;
use crate::auth::{BASIC_AUTH_SESSION_COOKIE, TWO_FACTOR_AUTH_COOKIE, decode_totp_secret};
use crate::handlers::{
    change_readonly_password, confirm_settings, delete_agent, disable_two_factor,
    enable_two_factor, refresh_node_token, require_readonly_auth, start_server_update,
    start_two_factor_setup, update_node_location_override, update_node_service_metadata,
};
use crate::registry::{IssueNodeRequest, issue_node};
use crate::set_protected_response_headers;
use crate::snapshot::{load_snapshot, persist_snapshot};
use crate::state::{SessionCommand, SessionControlHandle, SessionRefreshReply};
use crate::test_support::{fake_snapshot, synthetic_identity, test_server_config};
use nodelite_proto::{GeoIpLocation, ReadonlyAuthConfig, parse_server_config};

mod support;
use support::*;

mod alert_limits;
mod browser_auth;
mod concurrency;
mod config_redaction;
mod node_metadata_guards;
mod snapshot_concurrency;
mod traffic_cleanup;

#[tokio::test]
async fn settings_confirmation_grants_only_the_current_basic_browser_session() -> Result<()> {
    let harness = SettingsHarness::new(readonly_auth(false, None)).await?;
    let token = harness
        .state
        .two_factor_sessions
        .create_basic_auth_session(None)?;
    let other = harness
        .state
        .two_factor_sessions
        .create_basic_auth_session(None)?;
    let cookie = format!("{BASIC_AUTH_SESSION_COOKIE}={token}");
    let mut request = json_request(
        "/api/settings/confirm",
        &basic_auth_header("secret"),
        Some(&cookie),
        json!({ "current_password": "secret" }),
    );
    request
        .extensions_mut()
        .insert(axum::extract::ConnectInfo(SocketAddr::V4(
            SocketAddrV4::new(Ipv4Addr::LOCALHOST, 12345),
        )));
    let response = harness.app.clone().oneshot(request).await?;
    assert_eq!(response.status(), StatusCode::OK);
    assert!(
        harness
            .state
            .two_factor_sessions
            .sensitive_action_confirmed(&token, false)
    );
    assert!(
        !harness
            .state
            .two_factor_sessions
            .sensitive_action_confirmed(&other, false)
    );
    harness.cleanup().await;
    Ok(())
}

#[tokio::test]
async fn settings_password_change_covers_failure_and_persistence_paths() -> Result<()> {
    let harness = SettingsHarness::new(readonly_auth(false, None)).await?;

    let rejected = harness
        .app
        .clone()
        .oneshot(json_request(
            "/api/settings/password",
            &basic_auth_header("secret"),
            None,
            json!({
                "current_password": "wrong",
                "new_password": "VeryStrong123!",
            }),
        ))
        .await?;
    assert_eq!(rejected.status(), StatusCode::FORBIDDEN);

    let changed = harness
        .app
        .clone()
        .oneshot(json_request(
            "/api/settings/password",
            &basic_auth_header("secret"),
            None,
            json!({
                "current_password": "secret",
                "new_password": "VeryStrong123!",
            }),
        ))
        .await?;
    assert_eq!(changed.status(), StatusCode::OK);

    let persisted = parse_current_config(&harness.config_path).await?;
    assert_eq!(
        persisted
            .readonly_auth
            .as_ref()
            .map(|auth| auth.password.as_str()),
        Some("VeryStrong123!"),
    );
    let runtime_auth = harness.state.readonly_auth.read().await;
    assert_eq!(
        runtime_auth.expected_authorization.as_deref(),
        Some(basic_auth_header("VeryStrong123!").as_str()),
    );
    drop(runtime_auth);

    let old_header_rejected = harness
        .app
        .clone()
        .oneshot(json_request(
            "/api/settings/password",
            &basic_auth_header("secret"),
            None,
            json!({
                "current_password": "VeryStrong123!",
                "new_password": "AnotherStrong123!",
            }),
        ))
        .await?;
    assert_eq!(old_header_rejected.status(), StatusCode::UNAUTHORIZED);

    let weak_password_rejected = harness
        .app
        .clone()
        .oneshot(json_request(
            "/api/settings/password",
            &basic_auth_header("VeryStrong123!"),
            None,
            json!({
                "current_password": "VeryStrong123!",
                "new_password": "short",
            }),
        ))
        .await?;
    assert_eq!(weak_password_rejected.status(), StatusCode::BAD_REQUEST);

    harness.cleanup().await;
    Ok(())
}

#[tokio::test]
async fn settings_two_factor_enable_rejects_replayed_totp() -> Result<()> {
    let harness = SettingsHarness::new(readonly_auth(false, None)).await?;

    let setup = harness
        .app
        .clone()
        .oneshot(empty_post(
            "/api/settings/2fa/start",
            &basic_auth_header("secret"),
            None,
        ))
        .await?;
    assert_eq!(setup.status(), StatusCode::OK);
    let setup_body = response_json(setup).await?;
    let secret = setup_body["secret"]
        .as_str()
        .expect("setup response should include secret")
        .to_string();
    assert!(
        setup_body["otpauth_uri"]
            .as_str()
            .is_some_and(|uri| uri.contains(&secret))
    );

    let code = current_totp_code_with_margin(&secret).await;
    let enabled = harness
        .app
        .clone()
        .oneshot(json_request(
            "/api/settings/2fa/enable",
            &basic_auth_header("secret"),
            None,
            json!({
                "current_password": "secret",
                "secret": secret,
                "code": code,
            }),
        ))
        .await?;
    assert_status(enabled.status(), StatusCode::OK, enabled).await?;
    let persisted = parse_current_config(&harness.config_path).await?;
    let auth = persisted
        .readonly_auth
        .expect("auth should remain configured");
    assert!(auth.enable_2fa);
    assert!(auth.totp_secret.is_some());

    let auth_token = harness.state.two_factor_sessions.create_authenticated()?;
    let mut request = json_request(
        "/api/settings/confirm",
        &basic_auth_header("secret"),
        Some(&auth_cookie(&auth_token)),
        json!({ "code": code }),
    );
    request
        .extensions_mut()
        .insert(axum::extract::ConnectInfo(SocketAddr::V4(
            SocketAddrV4::new(Ipv4Addr::LOCALHOST, 12345),
        )));
    let replayed = harness.app.clone().oneshot(request).await?;
    assert_eq!(replayed.status(), StatusCode::FORBIDDEN);
    let replay_body = response_json(replayed).await?;
    assert_eq!(replay_body["message"], "confirmation was not accepted");

    harness.cleanup().await;
    Ok(())
}

#[tokio::test]
async fn settings_two_factor_disable_covers_password_failure_and_persistence() -> Result<()> {
    let harness = SettingsHarness::new(readonly_auth(true, Some(TEST_TOTP_SECRET))).await?;
    let auth_token = harness.state.two_factor_sessions.create_authenticated()?;
    let code = current_totp_code_with_margin(TEST_TOTP_SECRET).await;

    let wrong_password = harness
        .app
        .clone()
        .oneshot(json_request(
            "/api/settings/2fa/disable",
            &basic_auth_header("secret"),
            Some(&auth_cookie(&auth_token)),
            json!({
                "current_password": "wrong",
                "code": code,
            }),
        ))
        .await?;
    assert_eq!(wrong_password.status(), StatusCode::FORBIDDEN);

    let disabled = harness
        .app
        .clone()
        .oneshot(json_request(
            "/api/settings/2fa/disable",
            &basic_auth_header("secret"),
            Some(&auth_cookie(&auth_token)),
            json!({
                "current_password": "secret",
                "code": code,
            }),
        ))
        .await?;
    assert_status(disabled.status(), StatusCode::OK, disabled).await?;
    let persisted = parse_current_config(&harness.config_path).await?;
    let auth = persisted
        .readonly_auth
        .expect("auth should remain configured");
    assert!(!auth.enable_2fa);
    assert!(auth.totp_secret.is_none());

    harness.cleanup().await;
    Ok(())
}

const ROTATED_TOTP_SECRET: &str = "GEZDGNBVGY3TQOJQ";

async fn rotate_two_factor(
    harness: &SettingsHarness,
    auth_token: &str,
    current_code: Option<&str>,
) -> Result<axum::response::Response> {
    let mut body = json!({
        "current_password": "secret",
        "secret": ROTATED_TOTP_SECRET,
        "code": current_totp_code_with_margin(ROTATED_TOTP_SECRET).await,
    });
    if let Some(code) = current_code {
        body["current_code"] = json!(code);
    }
    Ok(harness
        .app
        .clone()
        .oneshot(json_request(
            "/api/settings/2fa/enable",
            &basic_auth_header("secret"),
            Some(&auth_cookie(auth_token)),
            body,
        ))
        .await?)
}

async fn persisted_totp_secret(harness: &SettingsHarness) -> Result<Option<String>> {
    Ok(parse_current_config(&harness.config_path)
        .await?
        .readonly_auth
        .and_then(|auth| auth.totp_secret))
}

#[tokio::test]
async fn replacing_an_enrolled_second_factor_requires_the_current_factor() -> Result<()> {
    let harness = SettingsHarness::new(readonly_auth(true, Some(TEST_TOTP_SECRET))).await?;
    let auth_token = harness.state.two_factor_sessions.create_authenticated()?;
    // A fresh login counts as confirmed; the gap is a session whose window has passed.
    harness
        .state
        .two_factor_sessions
        .expire_sensitive_confirmation_for_test(&auth_token);

    let unconfirmed = rotate_two_factor(&harness, &auth_token, None).await?;
    assert_eq!(unconfirmed.status(), StatusCode::PRECONDITION_REQUIRED);
    assert_eq!(
        persisted_totp_secret(&harness).await?.as_deref(),
        Some(TEST_TOTP_SECRET)
    );
    assert!(
        harness
            .state
            .two_factor_sessions
            .is_authenticated(&auth_token)
    );

    let wrong_current = rotate_two_factor(&harness, &auth_token, Some("000000")).await?;
    assert_eq!(wrong_current.status(), StatusCode::FORBIDDEN);
    assert_eq!(
        persisted_totp_secret(&harness).await?.as_deref(),
        Some(TEST_TOTP_SECRET)
    );

    harness.cleanup().await;
    Ok(())
}

#[tokio::test]
async fn confirmed_session_can_replace_the_second_factor_in_the_same_totp_step() -> Result<()> {
    let harness = SettingsHarness::new(readonly_auth(true, Some(TEST_TOTP_SECRET))).await?;
    let auth_token = harness.state.two_factor_sessions.create_authenticated()?;
    harness
        .state
        .two_factor_sessions
        .expire_sensitive_confirmation_for_test(&auth_token);
    // Confirm with the current factor the way the UI step-up does, consuming this step.
    let current = current_totp_code_with_margin(TEST_TOTP_SECRET).await;
    let confirmed = rotate_two_factor(&harness, &auth_token, Some(&current)).await?;
    assert_status(confirmed.status(), StatusCode::OK, confirmed).await?;
    assert_eq!(
        persisted_totp_secret(&harness).await?.as_deref(),
        Some(ROTATED_TOTP_SECRET)
    );
    assert!(
        !harness
            .state
            .two_factor_sessions
            .is_authenticated(&auth_token),
        "rotation revokes existing sessions"
    );

    harness.cleanup().await;
    Ok(())
}

#[tokio::test]
async fn step_up_confirmed_session_can_replace_the_second_factor() -> Result<()> {
    let harness = SettingsHarness::new(readonly_auth(true, Some(TEST_TOTP_SECRET))).await?;
    let auth_token = harness.state.two_factor_sessions.create_authenticated()?;
    harness
        .state
        .two_factor_sessions
        .expire_sensitive_confirmation_for_test(&auth_token);
    harness
        .state
        .two_factor_sessions
        .confirm_sensitive_action(&auth_token, true);
    let rotated = rotate_two_factor(&harness, &auth_token, None).await?;
    assert_status(rotated.status(), StatusCode::OK, rotated).await?;
    assert_eq!(
        persisted_totp_secret(&harness).await?.as_deref(),
        Some(ROTATED_TOTP_SECRET)
    );

    harness.cleanup().await;
    Ok(())
}

#[tokio::test]
async fn settings_node_token_refresh_covers_success_offline_and_timeout_paths() -> Result<()> {
    let harness = SettingsHarness::new(readonly_auth(false, None)).await?;

    let online_session = harness
        .state
        .shared
        .register_node(
            synthetic_identity(
                "online-refresh-01",
                "Online Refresh 01",
                "test",
                None,
                "itest",
            ),
            Some("127.0.0.1".to_string()),
            None,
            None,
        )
        .await;
    harness
        .state
        .shared
        .update_snapshot("online-refresh-01", online_session, fake_snapshot(1))
        .await;
    let (control, mut control_rx) = SessionControlHandle::channel();
    assert!(
        harness
            .state
            .shared
            .attach_session_control("online-refresh-01", online_session, control)
            .await
    );
    let refresh_task = tokio::spawn(async move {
        let Some(SessionCommand::RefreshToken {
            response,
            refresh_permit: _refresh_permit,
        }) = control_rx.recv().await
        else {
            return;
        };
        let _ = response.send(Ok(SessionRefreshReply {
            token_expires_at: UtcTimestamp::now() + jiff::SignedDuration::from_hours(24 * 30),
        }));
    });

    let refreshed = harness
        .app
        .clone()
        .oneshot(json_request(
            "/api/nodes/online-refresh-01/refresh-token",
            &basic_auth_header("secret"),
            None,
            json!({ "current_password": "secret" }),
        ))
        .await?;
    assert_eq!(refreshed.status(), StatusCode::OK);
    refresh_task.await?;

    let offline_session = harness
        .state
        .shared
        .register_node(
            synthetic_identity(
                "offline-refresh-01",
                "Offline Refresh 01",
                "test",
                None,
                "itest",
            ),
            None,
            None,
            None,
        )
        .await;
    harness
        .state
        .shared
        .mark_disconnected("offline-refresh-01", offline_session)
        .await;
    let offline = harness
        .app
        .clone()
        .oneshot(json_request(
            "/api/nodes/offline-refresh-01/refresh-token",
            &basic_auth_header("secret"),
            None,
            json!({ "current_password": "secret" }),
        ))
        .await?;
    assert_eq!(offline.status(), StatusCode::CONFLICT);

    let timeout_session = harness
        .state
        .shared
        .register_node(
            synthetic_identity(
                "timeout-refresh-01",
                "Timeout Refresh 01",
                "test",
                None,
                "itest",
            ),
            None,
            None,
            None,
        )
        .await;
    let (timeout_control, _timeout_rx) = SessionControlHandle::channel();
    assert!(
        harness
            .state
            .shared
            .attach_session_control("timeout-refresh-01", timeout_session, timeout_control)
            .await
    );
    let timed_out = harness
        .app
        .clone()
        .oneshot(json_request(
            "/api/nodes/timeout-refresh-01/refresh-token",
            &basic_auth_header("secret"),
            None,
            json!({ "current_password": "secret" }),
        ))
        .await?;
    assert_eq!(timed_out.status(), StatusCode::GATEWAY_TIMEOUT);

    harness.cleanup().await;
    Ok(())
}

#[tokio::test]
async fn settings_node_location_override_persists_and_updates_runtime_view() -> Result<()> {
    let harness = SettingsHarness::new(readonly_auth(false, None)).await?;
    issue_node(
        harness.state.registry.path(),
        IssueNodeRequest {
            node_id: "edge-hkg-01".to_string(),
            node_label: Some("Edge HKG 01".to_string()),
            tags: Vec::new(),
        },
    )
    .await?;
    harness.state.registry.reload().await?;

    let session_id = harness
        .state
        .shared
        .register_node(
            synthetic_identity("edge-hkg-01", "Edge HKG 01", "test", None, "itest"),
            Some("203.0.113.7".to_string()),
            Some(GeoIpLocation {
                country: "CN".to_string(),
                city: Some("Shenyang".to_string()),
                latitude: Some(41.8057),
                longitude: Some(123.4315),
            }),
            None,
        )
        .await;
    harness
        .state
        .shared
        .update_snapshot("edge-hkg-01", session_id, fake_snapshot(1))
        .await;

    let cookie = confirmed_basic_session_cookie(&harness)?;
    let saved = harness
        .app
        .clone()
        .oneshot(json_request(
            "/api/nodes/edge-hkg-01/location-override",
            &basic_auth_header("secret"),
            Some(&cookie),
            json!({
                "country": "香港",
                "city": "香港",
                "latitude": 22.3193,
                "longitude": 114.1694,
            }),
        ))
        .await?;
    assert_status(saved.status(), StatusCode::OK, saved).await?;

    let registered = registered_node(&harness, "edge-hkg-01").await?;
    let registry_override = registered
        .location_override()
        .expect("registry should retain manual location");
    assert_eq!(registry_override.country, "香港");
    assert_eq!(registry_override.city.as_deref(), Some("香港"));
    assert_eq!(registry_override.latitude, Some(22.3193));
    assert_eq!(registry_override.longitude, Some(114.1694));

    let status = harness
        .state
        .shared
        .get_status("edge-hkg-01")
        .await
        .expect("runtime node should exist");
    assert_eq!(status.geoip_country.as_deref(), Some("CN"));
    assert_eq!(status.geoip_city.as_deref(), Some("Shenyang"));
    assert_eq!(status.location_override_country.as_deref(), Some("香港"));
    assert_eq!(status.location_override_city.as_deref(), Some("香港"));
    assert_eq!(status.location_override_latitude, Some(22.3193));
    assert_eq!(status.location_override_longitude, Some(114.1694));

    let cleared = harness
        .app
        .clone()
        .oneshot(json_request(
            "/api/nodes/edge-hkg-01/location-override",
            &basic_auth_header("secret"),
            Some(&cookie),
            json!({
                "country": null,
                "city": null,
                "latitude": null,
                "longitude": null,
            }),
        ))
        .await?;
    assert_status(cleared.status(), StatusCode::OK, cleared).await?;

    let registered = registered_node(&harness, "edge-hkg-01").await?;
    assert!(registered.location_override().is_none());
    let status = harness
        .state
        .shared
        .get_status("edge-hkg-01")
        .await
        .expect("runtime node should remain visible");
    assert_eq!(status.geoip_country.as_deref(), Some("CN"));
    assert!(status.location_override_country.is_none());
    assert!(status.location_override_city.is_none());
    assert!(status.location_override_latitude.is_none());
    assert!(status.location_override_longitude.is_none());

    harness.cleanup().await;
    Ok(())
}

#[tokio::test]
async fn settings_agent_delete_revokes_enrollment_and_removes_runtime_node() -> Result<()> {
    let harness = SettingsHarness::new_with_audit(readonly_auth(false, None), true).await?;
    let issued = issue_node(
        harness.state.registry.path(),
        IssueNodeRequest {
            node_id: "edge-sin-01".to_string(),
            node_label: Some("Edge SIN 01".to_string()),
            tags: Vec::new(),
        },
    )
    .await?;
    harness.state.registry.reload().await?;
    harness
        .state
        .agent_logs
        .record_entries(
            "edge-sin-01",
            vec![nodelite_proto::AgentLogEntry {
                occurred_at: nodelite_proto::timestamp::UtcTimestamp::now().to_rfc3339(),
                level: nodelite_proto::NoticeLevel::Info,
                message: "before deletion".to_string(),
            }],
        )
        .await;
    harness
        .state
        .shared
        .register_node(
            synthetic_identity("edge-sin-01", "Edge SIN 01", "test", None, "itest"),
            Some("203.0.113.8".to_string()),
            None,
            None,
        )
        .await;
    assert!(
        harness
            .state
            .shared
            .get_status("edge-sin-01")
            .await
            .is_some()
    );
    let snapshot_path = harness.state.shared.config().snapshot_path.clone();
    persist_snapshot(
        snapshot_path.as_path(),
        &harness.state.shared.list_statuses().await,
    )
    .await?;

    let rejected = harness
        .app
        .clone()
        .oneshot(json_delete_request(
            "/api/settings/agents/edge-sin-01",
            &basic_auth_header("secret"),
            None,
            json!({ "current_password": "wrong" }),
        ))
        .await?;
    assert_eq!(rejected.status(), StatusCode::FORBIDDEN);
    assert_eq!(harness.state.registry.count().await, 1);
    assert_eq!(
        harness.state.agent_logs.list("edge-sin-01", 1).await.len(),
        1
    );

    let deleted = harness
        .app
        .clone()
        .oneshot(json_delete_request(
            "/api/settings/agents/edge-sin-01",
            &basic_auth_header("secret"),
            None,
            json!({ "current_password": "secret" }),
        ))
        .await?;
    assert_status(deleted.status(), StatusCode::OK, deleted).await?;
    assert!(
        harness
            .state
            .agent_logs
            .list("edge-sin-01", 1)
            .await
            .is_empty()
    );
    assert_eq!(harness.state.agent_logs.stats().await.estimated_bytes, 0);

    assert!(
        harness
            .state
            .registry
            .list_registered_nodes()
            .await
            .is_empty()
    );
    assert!(
        harness
            .state
            .shared
            .get_status("edge-sin-01")
            .await
            .is_none()
    );
    assert!(load_snapshot(snapshot_path.as_path()).await?.is_empty());
    assert!(
        harness
            .state
            .registry
            .consume_install_token(&issued.install_token)
            .await?
            .is_none()
    );

    let missing = harness
        .app
        .clone()
        .oneshot(json_delete_request(
            "/api/settings/agents/edge-sin-01",
            &basic_auth_header("secret"),
            None,
            json!({ "current_password": "secret" }),
        ))
        .await?;
    assert_eq!(missing.status(), StatusCode::NOT_FOUND);

    let audit_events = harness
        .state
        .audit_log
        .query(crate::audit::AuditQuery {
            start: None,
            end: None,
            event_type: Some(crate::audit::AuditEventType::ManagementAction),
            success: None,
            limit: 10,
        })
        .await
        .expect("management events should persist");
    assert!(audit_events.iter().any(|event| {
        event.success
            && event.user.as_deref() == Some("viewer")
            && event.node_id.as_deref() == Some("edge-sin-01")
            && event.details["action"] == "agent_deleted"
    }));
    assert!(audit_events.iter().any(|event| {
        !event.success
            && event.node_id.as_deref() == Some("edge-sin-01")
            && event.details["action"] == "agent_delete"
    }));

    harness.cleanup().await;
    Ok(())
}

#[tokio::test]
async fn settings_server_update_requires_sensitive_confirmation() -> Result<()> {
    let harness = SettingsHarness::new(readonly_auth(false, None)).await?;

    let missing_password = harness
        .app
        .clone()
        .oneshot(json_request(
            "/api/settings/update/server",
            &basic_auth_header("secret"),
            None,
            json!({}),
        ))
        .await?;
    assert_eq!(missing_password.status(), StatusCode::PRECONDITION_REQUIRED);

    let wrong_password = harness
        .app
        .clone()
        .oneshot(json_request(
            "/api/settings/update/server",
            &basic_auth_header("secret"),
            None,
            json!({ "current_password": "wrong" }),
        ))
        .await?;
    assert_eq!(wrong_password.status(), StatusCode::FORBIDDEN);

    harness.cleanup().await;
    Ok(())
}
