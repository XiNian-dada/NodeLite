//! 设置页 handlers:查询只读状态、修改认证设置、查看更新日志与触发敏感运维动作。
//!
//! 这里保留共享类型与导出,把读路径、认证变更、更新相关流程拆到独立子模块,
//! 避免继续膨胀成一个数百行的 monolith。

use std::net::SocketAddr;

use axum::http::{HeaderMap, header};

use crate::AppState;
use crate::admission::resolve_client_ip;
use crate::audit::{AuditEventType, NewAuditEvent};

mod agent_delete;
mod agent_install;
mod agent_update;
mod alerts;
mod config_edit;
mod helpers;
mod passkeys;
mod query;
mod security;
mod step_up;
mod subprocess;
mod types;
mod update_lock;
mod updates;

pub(crate) use agent_delete::delete_agent;
pub(crate) use agent_install::generate_agent_install;
pub(crate) use agent_update::{agent_update, start_agent_update};
pub(crate) use alerts::{alert_settings, update_alert_settings};
pub(crate) use passkeys::{
    delete_passkey, finish_passkey_registration, start_passkey_registration,
};
pub(crate) use query::settings;
pub(crate) use security::InlineConfirmationRejected;
pub(crate) use security::{
    change_readonly_password, disable_two_factor, enable_two_factor, start_two_factor_setup,
};
pub(crate) use step_up::{
    confirm_settings, finish_settings_passkey_confirmation, start_settings_passkey_confirmation,
};
pub(crate) use updates::{
    refresh_node_token, server_update_log, start_server_update, update_node_location_override,
    update_node_service_metadata,
};

use config_edit::{persist_auth_2fa_change, persist_auth_password_change};
use helpers::{
    generate_totp_secret, is_writable_paths_subset_of_install_root, otpauth_uri,
    server_update_cache_dir, server_update_install_root, server_update_log_path,
    server_update_shell_command, server_update_writable_paths, settings_json_error,
    validate_password_for_settings,
};
use subprocess::{UpdateLaunchMode, spawn_server_update_subprocess};
use types::{
    ChangePasswordRequest, DeleteAgentRequest, DeletePasskeyRequest, DisableTwoFactorRequest,
    EnableTwoFactorRequest, GenerateAgentInstallRequest, GenerateAgentInstallResponse,
    NodeTokenRefreshResponse, ServerUpdateLogQuery, ServerUpdateLogResponse, ServerUpdateMode,
    SettingsActionResponse, SettingsAgentToken, SettingsAuth, SettingsResponse, SettingsUpdates,
    StartPasskeyRegistrationRequest, StartServerUpdateRequest, StartServerUpdateResponse,
    TwoFactorSetupResponse, UpdateNodeLocationOverrideRequest, UpdateNodeServiceMetadataRequest,
};

pub(super) const MAX_UPDATE_LOG_CHUNK_BYTES: u64 = 128 * 1024;

pub(super) async fn record_management_action(
    state: &AppState,
    peer: SocketAddr,
    headers: &HeaderMap,
    username: &str,
    action: &str,
    target: Option<(&str, &str)>,
    success: bool,
) {
    let client_ip = resolve_client_ip(&state.shared.config().trusted_proxies, peer, headers);
    let mut event = NewAuditEvent::now(
        AuditEventType::ManagementAction,
        client_ip.to_string(),
        success,
    );
    event.user = Some(username.to_string());
    event.user_agent = headers
        .get(header::USER_AGENT)
        .and_then(|value| value.to_str().ok())
        .map(str::to_owned);
    if let Some(("node", node_id)) = target {
        event.node_id = Some(node_id.to_string());
    }
    event.details = match target {
        Some((target_type, target_id)) => {
            serde_json::json!({"action": action, "target_type": target_type, "target_id": target_id})
        }
        None => serde_json::json!({"action": action}),
    };
    state.audit_log.record_best_effort(event).await;
}
