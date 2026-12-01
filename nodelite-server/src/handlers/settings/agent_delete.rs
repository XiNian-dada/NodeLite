//! 网页端 Agent 注销：安全移除注册表条目并立即从运行态视图撤下节点。

use std::net::SocketAddr;

use axum::Json;
use axum::extract::{ConnectInfo, Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use tracing::{error, info};

use crate::AppState;
use crate::registry::RegistryError;
use crate::snapshot::persist_current_snapshot;

use super::security::settings_confirmation_error_for_sensitive_action;
use super::{DeleteAgentRequest, SettingsActionResponse, settings_json_error};

/// 注销一个 Agent，撤销其凭证以及待消费的安装令牌。
pub(crate) async fn delete_agent(
    State(state): State<AppState>,
    Path(node_id): Path<String>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Json(request): Json<DeleteAgentRequest>,
) -> Response {
    let current_auth = {
        let auth = state.readonly_auth.read().await;
        auth.config.clone()
    };
    let Some(current_auth) = current_auth else {
        return settings_json_error(StatusCode::CONFLICT, "readonly auth is not enabled");
    };
    if let Some(response) = settings_confirmation_error_for_sensitive_action(
        &state,
        &current_auth,
        &headers,
        request.current_password.as_deref(),
        request.code.as_deref(),
    ) {
        if response.status() == StatusCode::FORBIDDEN {
            super::record_management_action(
                &state,
                peer,
                &headers,
                &current_auth.username,
                "agent_delete",
                Some(("node", &node_id)),
                false,
            )
            .await;
        }
        return response;
    }

    // Keep revocation and ledger cleanup alive if the requesting browser disconnects.
    tokio::spawn(remove_agent(
        state,
        node_id,
        peer,
        headers,
        current_auth.username,
    ))
    .await
    .unwrap_or_else(|error| {
        error!(error = ?error, "agent removal task failed");
        settings_json_error(StatusCode::INTERNAL_SERVER_ERROR, "agent removal failed")
    })
}

async fn remove_agent(
    state: AppState,
    node_id: String,
    peer: SocketAddr,
    headers: HeaderMap,
    username: String,
) -> Response {
    let traffic_guard = state.history.traffic_lifecycle_lock.lock().await;
    let logs_guard = state.agent_logs.lifecycle_lock.lock().await;
    let removed = match state.registry.remove_node(&node_id).await {
        Ok(node) => node,
        Err(RegistryError::NodeNotFound(_)) => {
            drop(logs_guard);
            drop(traffic_guard);
            super::record_management_action(
                &state,
                peer,
                &headers,
                &username,
                "agent_delete",
                Some(("node", &node_id)),
                false,
            )
            .await;
            return settings_json_error(StatusCode::NOT_FOUND, "node not found");
        }
        Err(RegistryError::Validation { .. }) => {
            drop(logs_guard);
            drop(traffic_guard);
            super::record_management_action(
                &state,
                peer,
                &headers,
                &username,
                "agent_delete",
                Some(("node", &node_id)),
                false,
            )
            .await;
            return settings_json_error(StatusCode::BAD_REQUEST, "invalid node id");
        }
        Err(error) => {
            error!(error = ?error, node_id = %node_id, "failed to remove agent from registry");
            drop(logs_guard);
            drop(traffic_guard);
            super::record_management_action(
                &state,
                peer,
                &headers,
                &username,
                "agent_delete",
                Some(("node", &node_id)),
                false,
            )
            .await;
            return settings_json_error(
                StatusCode::INTERNAL_SERVER_ERROR,
                "failed to remove agent",
            );
        }
    };

    state.forget_runtime_node(&removed.node_id).await;
    state
        .agent_logs
        .forget_missing(&state.registry.node_ids().await)
        .await;
    drop(logs_guard);
    let traffic_result = state.history.forget_traffic(&removed.node_id).await;
    if let Err(error) =
        persist_current_snapshot(&state.shared, state.shared.config().snapshot_path.as_path()).await
    {
        error!(
            error = ?error,
            node_id = %removed.node_id,
            "failed to persist snapshot after removing agent"
        );
    }
    info!(node_id = %removed.node_id, "agent removed from settings page");
    if let Err(error) = traffic_result {
        error!(error = ?error, node_id = %removed.node_id, "agent revoked but traffic ledger cleanup failed");
        drop(traffic_guard);
        super::record_management_action(
            &state,
            peer,
            &headers,
            &username,
            "agent_deleted",
            Some(("node", &removed.node_id)),
            true,
        )
        .await;
        return settings_json_error(
            StatusCode::INTERNAL_SERVER_ERROR,
            "agent revoked; traffic ledger cleanup failed",
        );
    }

    drop(traffic_guard);
    super::record_management_action(
        &state,
        peer,
        &headers,
        &username,
        "agent_deleted",
        Some(("node", &removed.node_id)),
        true,
    )
    .await;
    (
        StatusCode::OK,
        Json(SettingsActionResponse {
            ok: true,
            message: "agent removed".to_string(),
        }),
    )
        .into_response()
}
