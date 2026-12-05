//! 系统设置请求与响应数据结构定义模块。
//!
//! 定义安全配置脱敏视图、告警规则设置、密码修改与安装请求等序列化结构。

use nodelite_proto::timestamp::UtcTimestamp;
use nodelite_proto::{
    AlertChannel, AlertComparator, AlertMetric, AlertScopeMode, AlertSeverity, AlertSmtpTransport,
};
use serde::{Deserialize, Serialize};

use crate::passkeys::PasskeySummary;
use crate::registry::TrafficAccounting;

/// Marks a field as present so `null` can be told apart from an omitted field.
fn present<'de, D, T>(deserializer: D) -> Result<Option<Option<T>>, D::Error>
where
    D: serde::Deserializer<'de>,
    T: Deserialize<'de>,
{
    Option::<T>::deserialize(deserializer).map(Some)
}

/// 设置页读取的服务端与安全状态。这里刻意不包含任何 token / password 明文。
#[derive(Debug, Serialize)]
pub(crate) struct SettingsResponse {
    pub(crate) service: &'static str,
    pub(crate) server_version: &'static str,
    pub(crate) repository: &'static str,
    pub(crate) public_base_url: String,
    pub(crate) listen: String,
    pub(crate) config_path: String,
    pub(crate) registry_path: String,
    pub(crate) history_db_path: String,
    pub(crate) snapshot_path: String,
    pub(crate) history_retention_hours: u64,
    pub(crate) refresh_interval_secs: u64,
    pub(crate) auth: SettingsAuth,
    pub(crate) updates: SettingsUpdates,
    pub(crate) agents: Vec<SettingsAgentToken>,
}

#[derive(Debug, Serialize)]
pub(crate) struct SettingsAuth {
    pub(crate) enabled: bool,
    pub(crate) username: Option<String>,
    pub(crate) two_factor_enabled: bool,
    pub(crate) totp_secret_configured: bool,
    pub(crate) passkeys: Vec<PasskeySummary>,
    pub(crate) session_ttl_secs: u64,
    pub(crate) pending_ttl_secs: u64,
}

#[derive(Debug, Serialize)]
pub(crate) struct SettingsUpdates {
    pub(crate) latest_release_url: String,
    pub(crate) server_upgrade_command: String,
    pub(crate) agent_upgrade_command: String,
}

#[derive(Debug, Serialize)]
pub(crate) struct SettingsAgentToken {
    pub(crate) traffic_control: Option<nodelite_proto::TrafficControlStatus>,
    pub(crate) node_id: String,
    pub(crate) node_label: String,
    pub(crate) online: bool,
    pub(crate) agent_version: Option<String>,
    pub(crate) remote_ip: Option<String>,
    pub(crate) tags: Vec<String>,
    pub(crate) token_expires_at: Option<UtcTimestamp>,
    pub(crate) token_expires_in_secs: Option<i64>,
    pub(crate) service_expires_at: Option<UtcTimestamp>,
    pub(crate) service_unlimited: bool,
    pub(crate) renewal_price: Option<String>,
    pub(crate) traffic_limit_bytes: Option<u64>,
    pub(crate) traffic_used_bytes: Option<u64>,
    pub(crate) traffic_accounting: TrafficAccounting,
    pub(crate) traffic_throttle_kbps: Option<u64>,
    pub(crate) geoip_country: Option<String>,
    pub(crate) geoip_city: Option<String>,
    pub(crate) geoip_latitude: Option<f64>,
    pub(crate) geoip_longitude: Option<f64>,
    pub(crate) location_override_country: Option<String>,
    pub(crate) location_override_city: Option<String>,
    pub(crate) location_override_latitude: Option<f64>,
    pub(crate) location_override_longitude: Option<f64>,
}

#[derive(Debug, Deserialize)]
/// Omitted fields keep their stored value; an explicit `null` clears a nullable field.
pub(crate) struct UpdateNodeServiceMetadataRequest {
    #[serde(default, deserialize_with = "present")]
    pub(crate) service_expires_at: Option<Option<UtcTimestamp>>,
    #[serde(default)]
    pub(crate) service_unlimited: Option<bool>,
    #[serde(default, deserialize_with = "present")]
    pub(crate) renewal_price: Option<Option<String>>,
    #[serde(default, deserialize_with = "present")]
    pub(crate) traffic_limit_bytes: Option<Option<u64>>,
    #[serde(default)]
    pub(crate) traffic_accounting: Option<TrafficAccounting>,
    #[serde(default, deserialize_with = "present")]
    pub(crate) traffic_throttle_kbps: Option<Option<u64>>,
    #[serde(default)]
    pub(crate) current_password: Option<String>,
    #[serde(default)]
    pub(crate) code: Option<String>,
}

#[derive(Debug, Deserialize)]
pub(crate) struct UpdateNodeLocationOverrideRequest {
    #[serde(default)]
    pub(crate) country: Option<String>,
    #[serde(default)]
    pub(crate) city: Option<String>,
    #[serde(default)]
    pub(crate) latitude: Option<f64>,
    #[serde(default)]
    pub(crate) longitude: Option<f64>,
    #[serde(default)]
    pub(crate) current_password: Option<String>,
    #[serde(default)]
    pub(crate) code: Option<String>,
}

#[derive(Debug, Deserialize)]
pub(crate) struct ChangePasswordRequest {
    pub(crate) current_password: String,
    pub(crate) new_password: String,
}

#[derive(Debug, Deserialize)]
pub(crate) struct StartServerUpdateRequest {
    pub(crate) current_password: Option<String>,
    pub(crate) code: Option<String>,
    #[serde(default)]
    pub(crate) mode: ServerUpdateMode,
    #[serde(default)]
    pub(crate) release_tag: Option<String>,
}

#[derive(Debug, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub(crate) enum ServerUpdateMode {
    #[default]
    Stable,
    Test,
}

#[derive(Debug, Deserialize)]
pub(crate) struct ServerUpdateLogQuery {
    pub(crate) offset: Option<u64>,
}

#[derive(Debug, Serialize)]
pub(crate) struct ServerUpdateLogResponse {
    pub(crate) exists: bool,
    pub(crate) offset: u64,
    pub(crate) next_offset: u64,
    pub(crate) text: String,
}

#[derive(Debug, Serialize)]
pub(crate) struct TwoFactorSetupResponse {
    pub(crate) secret: String,
    pub(crate) otpauth_uri: String,
    pub(crate) qr_svg: String,
}

#[derive(Debug, Deserialize)]
pub(crate) struct EnableTwoFactorRequest {
    pub(crate) current_password: String,
    pub(crate) secret: String,
    pub(crate) code: String,
    /// Code from the factor already enrolled; replacing it needs the current factor too.
    #[serde(default)]
    pub(crate) current_code: Option<String>,
}

#[derive(Debug, Deserialize)]
pub(crate) struct DisableTwoFactorRequest {
    pub(crate) current_password: String,
    #[serde(default)]
    pub(crate) code: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct StartPasskeyRegistrationRequest {
    pub(crate) label: String,
    #[serde(default)]
    pub(crate) current_password: Option<String>,
    #[serde(default)]
    pub(crate) code: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct DeletePasskeyRequest {
    #[serde(default)]
    pub(crate) current_password: Option<String>,
    #[serde(default)]
    pub(crate) code: Option<String>,
}

#[derive(Debug, Serialize)]
pub(crate) struct SettingsActionResponse {
    pub(crate) ok: bool,
    pub(crate) message: String,
}

#[derive(Debug, Serialize)]
pub(crate) struct StartServerUpdateResponse {
    pub(crate) ok: bool,
    pub(crate) message: String,
    pub(crate) log_offset: u64,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct GenerateAgentInstallRequest {
    pub(crate) node_id: String,
    #[serde(default)]
    pub(crate) node_label: Option<String>,
    #[serde(default)]
    pub(crate) tags: Vec<String>,
    #[serde(default)]
    pub(crate) current_password: Option<String>,
    #[serde(default)]
    pub(crate) code: Option<String>,
}

#[derive(Debug, Serialize)]
pub(crate) struct GenerateAgentInstallResponse {
    pub(crate) ok: bool,
    pub(crate) message: String,
    pub(crate) node_id: String,
    pub(crate) node_label: String,
    pub(crate) created: bool,
    pub(crate) install_token_expires_at: UtcTimestamp,
    pub(crate) install_command: String,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct DeleteAgentRequest {
    #[serde(default)]
    pub(crate) current_password: Option<String>,
    #[serde(default)]
    pub(crate) code: Option<String>,
}

#[derive(Debug, Serialize)]
pub(crate) struct NodeTokenRefreshResponse {
    pub(crate) ok: bool,
    pub(crate) message: String,
    pub(crate) token_expires_at: Option<UtcTimestamp>,
    pub(crate) token_expires_in_secs: Option<i64>,
}

#[derive(Debug, Serialize)]
pub(crate) struct AlertSettingsResponse {
    pub(crate) config: AlertSettingsView,
    pub(crate) preview: AlertPreview,
}

#[derive(Debug, Serialize)]
pub(crate) struct AlertSettingsView {
    pub(crate) enabled: bool,
    pub(crate) smtp: AlertSmtpSettingsView,
    pub(crate) webhook: AlertWebhookSettingsView,
    pub(crate) rules: Vec<AlertRuleView>,
    pub(crate) inspection: InspectionSettingsView,
}

#[derive(Debug, Serialize)]
pub(crate) struct AlertSmtpSettingsView {
    pub(crate) enabled: bool,
    pub(crate) host: String,
    pub(crate) port: u16,
    pub(crate) username: String,
    pub(crate) sender: String,
    pub(crate) recipients: Vec<String>,
    pub(crate) transport: AlertSmtpTransport,
    pub(crate) send_resolved: bool,
    pub(crate) password_configured: bool,
}

#[derive(Debug, Serialize)]
pub(crate) struct AlertWebhookSettingsView {
    pub(crate) enabled: bool,
    pub(crate) url: String,
    pub(crate) send_resolved: bool,
    pub(crate) secret_configured: bool,
}

#[derive(Debug, Serialize)]
pub(crate) struct AlertRuleView {
    pub(crate) id: String,
    pub(crate) name: String,
    pub(crate) enabled: bool,
    pub(crate) metric: AlertMetric,
    pub(crate) comparator: AlertComparator,
    pub(crate) threshold: u64,
    pub(crate) window_minutes: u64,
    pub(crate) severity: AlertSeverity,
    pub(crate) scope_mode: AlertScopeMode,
    pub(crate) node_ids: Vec<String>,
    pub(crate) tags: Vec<String>,
    pub(crate) delivery: Vec<AlertChannel>,
    pub(crate) cooldown_minutes: u64,
    pub(crate) send_resolved: bool,
}

#[derive(Debug, Serialize)]
pub(crate) struct InspectionSettingsView {
    pub(crate) enabled: bool,
    pub(crate) local_time: String,
    pub(crate) lookback_hours: u64,
    pub(crate) delivery: Vec<AlertChannel>,
    pub(crate) offline_grace_minutes: u64,
    pub(crate) latency_warn_ms: u64,
    pub(crate) cpu_warn_percent: u64,
    pub(crate) memory_warn_percent: u64,
}

#[derive(Debug, Serialize)]
pub(crate) struct AlertPreview {
    pub(crate) generated_at: UtcTimestamp,
    pub(crate) triggered_rules: Vec<TriggeredRulePreview>,
    pub(crate) inspection: InspectionPreview,
}

#[derive(Debug, Serialize)]
pub(crate) struct TriggeredRulePreview {
    pub(crate) rule_id: String,
    pub(crate) rule_name: String,
    pub(crate) severity: AlertSeverity,
    pub(crate) node_ids: Vec<String>,
}

#[derive(Debug, Serialize)]
pub(crate) struct InspectionPreview {
    pub(crate) total_nodes: usize,
    pub(crate) offline_nodes: usize,
    pub(crate) latency_nodes: usize,
    pub(crate) cpu_hot_nodes: usize,
    pub(crate) memory_hot_nodes: usize,
    pub(crate) highlights: Vec<InspectionHighlight>,
}

#[derive(Debug, Serialize)]
pub(crate) struct InspectionHighlight {
    pub(crate) node_id: String,
    pub(crate) node_label: String,
    pub(crate) events: Vec<InspectionHighlightEvent>,
}

#[derive(Debug, Serialize)]
pub(crate) struct InspectionHighlightEvent {
    pub(crate) occurred_at: UtcTimestamp,
    pub(crate) summary: String,
}

#[derive(Debug, Deserialize)]
pub(crate) struct UpdateAlertSettingsRequest {
    pub(crate) current_password: Option<String>,
    pub(crate) code: Option<String>,
    pub(crate) enabled: bool,
    pub(crate) smtp: UpdateAlertSmtpSettingsRequest,
    pub(crate) webhook: UpdateAlertWebhookSettingsRequest,
    pub(crate) rules: Vec<UpdateAlertRuleRequest>,
    pub(crate) inspection: UpdateInspectionSettingsRequest,
}

#[derive(Debug, Deserialize)]
pub(crate) struct UpdateAlertSmtpSettingsRequest {
    pub(crate) enabled: bool,
    pub(crate) host: String,
    pub(crate) port: u16,
    pub(crate) username: String,
    pub(crate) password: Option<String>,
    #[serde(default)]
    pub(crate) clear_password: bool,
    pub(crate) sender: String,
    pub(crate) recipients: Vec<String>,
    pub(crate) transport: AlertSmtpTransport,
    pub(crate) send_resolved: bool,
}

#[derive(Debug, Deserialize)]
pub(crate) struct UpdateAlertWebhookSettingsRequest {
    pub(crate) enabled: bool,
    pub(crate) url: String,
    pub(crate) secret: Option<String>,
    #[serde(default)]
    pub(crate) clear_secret: bool,
    pub(crate) send_resolved: bool,
}

#[derive(Debug, Deserialize)]
pub(crate) struct UpdateAlertRuleRequest {
    pub(crate) id: String,
    pub(crate) name: String,
    pub(crate) enabled: bool,
    pub(crate) metric: AlertMetric,
    pub(crate) comparator: AlertComparator,
    pub(crate) threshold: u64,
    pub(crate) window_minutes: u64,
    pub(crate) severity: AlertSeverity,
    pub(crate) scope_mode: AlertScopeMode,
    #[serde(default)]
    pub(crate) node_ids: Vec<String>,
    #[serde(default)]
    pub(crate) tags: Vec<String>,
    #[serde(default)]
    pub(crate) delivery: Vec<AlertChannel>,
    pub(crate) cooldown_minutes: u64,
    pub(crate) send_resolved: bool,
}

#[derive(Debug, Deserialize)]
pub(crate) struct UpdateInspectionSettingsRequest {
    pub(crate) enabled: bool,
    pub(crate) local_time: String,
    pub(crate) lookback_hours: u64,
    pub(crate) delivery: Vec<AlertChannel>,
    pub(crate) offline_grace_minutes: u64,
    pub(crate) latency_warn_ms: u64,
    pub(crate) cpu_warn_percent: u64,
    pub(crate) memory_warn_percent: u64,
}
