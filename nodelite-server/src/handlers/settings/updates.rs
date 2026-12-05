//! 服务端在线更新与节点动态配置管理路由模块。
//!
//! 提供版本升级脚本触发、更新日志流式读取、节点地理位置手动覆盖与服务元数据调整。

use std::time::Duration;

use axum::Json;
use axum::extract::{Path as AxumPath, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use nodelite_proto::timestamp::UtcTimestamp;
use tokio::fs;
use tokio::io::{AsyncReadExt, AsyncSeekExt, SeekFrom};
use tokio::time::timeout;
use tracing::{error, info};

use crate::AppState;
use crate::registry::NodeServiceMetadataPatch;
use crate::sanitize::valid_test_release_tag;

use super::security::{settings_confirmation_error_for_sensitive_action, settings_write_guard};
use super::{
    MAX_UPDATE_LOG_CHUNK_BYTES, NodeTokenRefreshResponse, ServerUpdateLogQuery,
    ServerUpdateLogResponse, ServerUpdateMode, SettingsActionResponse, StartServerUpdateRequest,
    StartServerUpdateResponse, UpdateLaunchMode, UpdateNodeLocationOverrideRequest,
    UpdateNodeServiceMetadataRequest, is_writable_paths_subset_of_install_root,
    server_update_cache_dir, server_update_install_root, server_update_log_path,
    server_update_shell_command, server_update_writable_paths, settings_json_error,
    spawn_server_update_subprocess,
};

#[cfg(not(test))]
const LIVE_TOKEN_REFRESH_TIMEOUT: Duration = Duration::from_secs(20);
#[cfg(test)]
const LIVE_TOKEN_REFRESH_TIMEOUT: Duration = Duration::from_millis(50);

/// 从网页端手动触发一次服务端升级。
pub(crate) async fn start_server_update(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(request): Json<StartServerUpdateRequest>,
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
        return response;
    }

    let release_tag = match request.mode {
        ServerUpdateMode::Stable if request.release_tag.is_none() => None,
        ServerUpdateMode::Test => {
            let Some(tag) = request
                .release_tag
                .as_deref()
                .filter(|tag| valid_test_release_tag(tag))
            else {
                return settings_json_error(StatusCode::BAD_REQUEST, "invalid test release tag");
            };
            Some(tag)
        }
        ServerUpdateMode::Stable => {
            return settings_json_error(
                StatusCode::BAD_REQUEST,
                "stable updates do not accept a release tag",
            );
        }
    };
    let log_path = server_update_log_path(state.shared.config());
    let cache_dir = server_update_cache_dir(state.shared.config());
    let command =
        server_update_shell_command(&log_path, &cache_dir, release_tag, &state.config_path);
    let writable_paths = server_update_writable_paths(state.shared.config(), &state.config_path);
    let install_root = server_update_install_root(state.shared.config());
    if !is_writable_paths_subset_of_install_root(
        &writable_paths,
        &install_root,
        &state.config_path,
        state.shared.config(),
    ) {
        error!(
            install_root = %install_root.display(),
            paths = ?writable_paths,
            "server update writable paths escaped the allowed roots"
        );
        return settings_json_error(
            StatusCode::INTERNAL_SERVER_ERROR,
            "failed to start server update",
        );
    }
    if let Err(error) = super::update_lock::check_update_idle(&log_path) {
        if error.kind() == std::io::ErrorKind::WouldBlock {
            return settings_json_error(StatusCode::CONFLICT, "server update is already running");
        }
        return settings_json_error(
            StatusCode::INTERNAL_SERVER_ERROR,
            "failed to check server update lock",
        );
    }
    let log_offset = fs::metadata(&log_path)
        .await
        .map(|metadata| metadata.len())
        .unwrap_or(0);
    let unit_name = "nodelite-server-web-update";
    match spawn_server_update_subprocess(unit_name, &command, &writable_paths).await {
        Ok(launch_mode) => {
            let launch_mode = match launch_mode {
                UpdateLaunchMode::Systemd => "systemd",
            };
            info!(
                unit = %unit_name,
                launch_mode,
                "manual server update started from settings page"
            );
            (
                StatusCode::ACCEPTED,
                Json(StartServerUpdateResponse {
                    ok: true,
                    message: "server update started; the service may restart shortly".to_string(),
                    log_offset,
                }),
            )
                .into_response()
        }
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
            settings_json_error(StatusCode::CONFLICT, "server update is already running")
        }
        Err(error) => {
            error!(error = ?error, "failed to start manual server update");
            settings_json_error(
                StatusCode::INTERNAL_SERVER_ERROR,
                "failed to start server update",
            )
        }
    }
}

/// 节点级敏感操作:通过当前在线 WebSocket 会话立即续期指定 Agent 的 token。
pub(crate) async fn refresh_node_token(
    State(state): State<AppState>,
    AxumPath(node_id): AxumPath<String>,
    headers: HeaderMap,
    Json(request): Json<StartServerUpdateRequest>,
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
        return response;
    }

    let Some(node) = state.shared.get_status(&node_id).await else {
        return settings_json_error(StatusCode::NOT_FOUND, "node not found");
    };
    if !node.online {
        return settings_json_error(
            StatusCode::CONFLICT,
            "node is offline; online refresh requires an active agent session",
        );
    }

    let refresh_receiver = match state.shared.request_live_token_refresh(&node_id).await {
        Ok(receiver) => receiver,
        Err(error) => {
            return settings_json_error(StatusCode::CONFLICT, error.to_string());
        }
    };

    let refresh_result = match timeout(LIVE_TOKEN_REFRESH_TIMEOUT, refresh_receiver).await {
        Ok(Ok(result)) => result,
        Ok(Err(_)) => {
            return settings_json_error(
                StatusCode::CONFLICT,
                "agent session closed before refresh completed",
            );
        }
        Err(_) => {
            return settings_json_error(
                StatusCode::GATEWAY_TIMEOUT,
                "timed out waiting for agent token refresh",
            );
        }
    };

    let token_expires_at = match refresh_result {
        Ok(reply) => Some(reply.token_expires_at),
        Err(message) => {
            error!(node_id = %node_id, error = %message, "manual online token refresh failed");
            return settings_json_error(
                StatusCode::BAD_GATEWAY,
                "failed to refresh token on the online agent",
            );
        }
    };
    let now = UtcTimestamp::now();

    (
        StatusCode::OK,
        Json(NodeTokenRefreshResponse {
            ok: true,
            message: "agent token refreshed and pushed to the online node".to_string(),
            token_expires_at,
            token_expires_in_secs: token_expires_at.map(|expires_at| (expires_at - now).as_secs()),
        }),
    )
        .into_response()
}

pub(crate) async fn update_node_service_metadata(
    State(state): State<AppState>,
    AxumPath(node_id): AxumPath<String>,
    headers: HeaderMap,
    Json(request): Json<UpdateNodeServiceMetadataRequest>,
) -> Response {
    // Traffic limits and throttles reach the agent's `tc` rules, so these writes need the
    // same auth and step-up checks as every other settings write.
    if let Some(response) = settings_write_guard(
        &state,
        &headers,
        request.current_password.as_deref(),
        request.code.as_deref(),
    )
    .await
    {
        return response;
    }
    match state
        .registry
        .update_service_metadata_patch(
            &node_id,
            NodeServiceMetadataPatch {
                service_expires_at: request.service_expires_at,
                service_unlimited: request.service_unlimited,
                renewal_price: request.renewal_price,
                traffic_limit_bytes: request.traffic_limit_bytes,
                traffic_accounting: request.traffic_accounting,
                traffic_throttle_kbps: request.traffic_throttle_kbps,
            },
        )
        .await
    {
        Ok(_) => (
            StatusCode::OK,
            Json(SettingsActionResponse {
                ok: true,
                message: "node service metadata saved".to_string(),
            }),
        )
            .into_response(),
        Err(crate::registry::RegistryError::NodeNotFound(_)) => {
            settings_json_error(StatusCode::NOT_FOUND, "node not found")
        }
        Err(error) => settings_json_error(StatusCode::BAD_REQUEST, error.to_string()),
    }
}

pub(crate) async fn update_node_location_override(
    State(state): State<AppState>,
    AxumPath(node_id): AxumPath<String>,
    headers: HeaderMap,
    Json(request): Json<UpdateNodeLocationOverrideRequest>,
) -> Response {
    if let Some(response) = settings_write_guard(
        &state,
        &headers,
        request.current_password.as_deref(),
        request.code.as_deref(),
    )
    .await
    {
        return response;
    }
    match state
        .registry
        .update_location_override(
            &node_id,
            request.country,
            request.city,
            request.latitude,
            request.longitude,
        )
        .await
    {
        Ok(node) => {
            state
                .shared
                .update_location_override(&node_id, node.location_override())
                .await;
            (
                StatusCode::OK,
                Json(SettingsActionResponse {
                    ok: true,
                    message: "node location override saved".to_string(),
                }),
            )
                .into_response()
        }
        Err(crate::registry::RegistryError::NodeNotFound(_)) => {
            settings_json_error(StatusCode::NOT_FOUND, "node not found")
        }
        Err(error) => settings_json_error(StatusCode::BAD_REQUEST, error.to_string()),
    }
}

pub(crate) async fn server_update_log(
    State(state): State<AppState>,
    Query(query): Query<ServerUpdateLogQuery>,
) -> Response {
    let log_path = server_update_log_path(state.shared.config());
    let metadata = match fs::metadata(&log_path).await {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Json(ServerUpdateLogResponse {
                exists: false,
                offset: 0,
                next_offset: 0,
                text: String::new(),
            })
            .into_response();
        }
        Err(error) => {
            error!(error = ?error, path = %log_path.display(), "failed to inspect update log");
            return settings_json_error(
                StatusCode::INTERNAL_SERVER_ERROR,
                "failed to inspect update log",
            );
        }
    };

    let file_len = metadata.len();
    let requested_offset = query.offset.unwrap_or(0).min(file_len);
    let capped_offset = requested_offset.max(file_len.saturating_sub(MAX_UPDATE_LOG_CHUNK_BYTES));
    let mut file = match fs::File::open(&log_path).await {
        Ok(file) => file,
        Err(error) => {
            error!(error = ?error, path = %log_path.display(), "failed to open update log");
            return settings_json_error(
                StatusCode::INTERNAL_SERVER_ERROR,
                "failed to open update log",
            );
        }
    };
    if let Err(error) = file.seek(SeekFrom::Start(capped_offset)).await {
        error!(error = ?error, path = %log_path.display(), "failed to seek update log");
        return settings_json_error(
            StatusCode::INTERNAL_SERVER_ERROR,
            "failed to read update log",
        );
    }
    let mut bytes = Vec::new();
    if let Err(error) = file.read_to_end(&mut bytes).await {
        error!(error = ?error, path = %log_path.display(), "failed to read update log");
        return settings_json_error(
            StatusCode::INTERNAL_SERVER_ERROR,
            "failed to read update log",
        );
    }
    let next_offset = capped_offset.saturating_add(bytes.len() as u64);
    Json(ServerUpdateLogResponse {
        exists: true,
        offset: capped_offset,
        next_offset,
        text: String::from_utf8_lossy(&bytes).into_owned(),
    })
    .into_response()
}

#[cfg(test)]
mod update_mode_tests {
    use crate::sanitize::valid_test_release_tag;

    #[test]
    fn accepts_only_versioned_prerelease_tags() {
        assert!(valid_test_release_tag("v3.0.3-rc.2"));
        assert!(valid_test_release_tag("3.1.0-beta.1"));
        for tag in [
            "v3.0.3",
            "../evil",
            "v3.0.3-",
            "v3.0.3-rc/1",
            "v3.0-rc.1",
            "v3.0.3-rc;id",
        ] {
            assert!(!valid_test_release_tag(tag), "{tag} must be rejected");
        }
    }
}
