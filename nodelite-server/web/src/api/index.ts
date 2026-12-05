/**
 * Typed wrappers per legacy endpoint inventory. Response shapes live in
 * ./types so components can import them without dragging in the client.
 */

import { api } from './client';
import type {
  AgentLogEntry,
  AgentUpdateView,
  AlertSettingsResponse,
  AuditLogEntry,
  BootstrapResponse,
  ChangePasswordRequest,
  DisableTwoFactorRequest,
  EnableTwoFactorRequest,
  GenerateAgentInstallRequest,
  GenerateAgentInstallResponse,
  HistoryPoint,
  HistoryQuery,
  LastLoginInfo,
  NodeListItem,
  NodeStatus,
  NodeTokenRefreshResponse,
  OverviewData,
  PasskeyCredentialResponse,
  PasskeyAuthenticationOptions,
  PasskeyRegistrationOptions,
  PasskeySummary,
  ReauthPayload,
  RefreshNodeTokenRequest,
  SettingsActionResponse,
  SettingsResponse,
  ServerUpdateLogResponse,
  StartPasskeyRegistrationRequest,
  StartServerUpdateRequest,
  StartServerUpdateResponse,
  TwoFactorSetupResponse,
  UpdateNodeLocationOverrideRequest,
  UpdateAlertSettingsRequest,
  UpdateNodeServiceMetadataRequest,
} from './types';

export type {
  AgentLogEntry,
  AlertChannel,
  AlertComparator,
  AlertMetric,
  AlertPreview,
  AlertRuleView,
  AlertScopeMode,
  AlertSettingsResponse,
  AlertSettingsView,
  AlertSeverity,
  AlertSmtpSettingsView,
  AlertSmtpTransport,
  AlertWebhookSettingsView,
  AuditLogEntry,
  BootstrapResponse,
  ChangePasswordRequest,
  DisableTwoFactorRequest,
  DiskUsage,
  EnableTwoFactorRequest,
  GenerateAgentInstallRequest,
  GenerateAgentInstallResponse,
  HistoryPoint,
  HistoryQuery,
  InspectionHighlight,
  InspectionHighlightEvent,
  InspectionPreview,
  InspectionSettingsView,
  LastLoginInfo,
  LogLevel,
  NodeIdentity,
  NodeListItem,
  NodeListIdentity,
  NodeListSnapshot,
  NodeSnapshot,
  NodeStatus,
  NodeTokenRefreshResponse,
  OverviewData,
  PasskeyCredentialResponse,
  PasskeyAuthenticationOptions,
  PasskeyRegistrationOptions,
  PasskeySummary,
  ReauthPayload,
  RefreshNodeTokenRequest,
  SettingsActionResponse,
  StartPasskeyRegistrationRequest,
  StartServerUpdateRequest,
  StartServerUpdateResponse,
  SettingsAgentToken,
  SettingsAuth,
  SettingsResponse,
  SettingsUpdates,
  ServerUpdateLogResponse,
  TrafficAccounting,
  TriggeredRulePreview,
  TwoFactorSetupResponse,
  UpdateAlertRuleRequest,
  UpdateAlertSettingsRequest,
  UpdateAlertSmtpSettingsRequest,
  UpdateAlertWebhookSettingsRequest,
  UpdateInspectionSettingsRequest,
  UpdateNodeLocationOverrideRequest,
  UpdateNodeServiceMetadataRequest,
} from './types';

function postJson<T>(path: string, body: unknown): Promise<T> {
  return api<T>(path, {
    method: 'POST',
    headers: { 'content-type': 'application/json' },
    body: JSON.stringify(body),
  });
}

function deleteJson<T>(path: string, body: unknown): Promise<T> {
  return api<T>(path, {
    method: 'DELETE',
    headers: { 'content-type': 'application/json' },
    body: JSON.stringify(body),
  });
}

export const apiClient = {
  bootstrap: () => api<BootstrapResponse>('/api/bootstrap'),
  overview: (signal?: AbortSignal) =>
    api<OverviewData>('/api/overview', signal ? { signal } : undefined),
  listNodes: (signal?: AbortSignal) =>
    api<NodeListItem[]>('/api/nodes', signal ? { signal } : undefined),
  /** Full per-node status (NodeStatus), not the lightweight list shape. */
  nodeStatus: (id: string) => api<NodeStatus>(`/api/nodes/${encodeURIComponent(id)}`),
  nodeHistory: (id: string, query: HistoryQuery = {}) => {
    const params = new URLSearchParams();
    if (query.windowHours !== undefined) {
      params.set('window_hours', String(query.windowHours));
    }
    if (query.maxPoints !== undefined) {
      params.set('max_points', String(query.maxPoints));
    }
    if (query.start !== undefined) {
      params.set('start', String(query.start));
    }
    if (query.end !== undefined) {
      params.set('end', String(query.end));
    }
    const qs = params.toString();
    const suffix = qs ? `?${qs}` : '';
    return api<HistoryPoint[]>(`/api/nodes/${encodeURIComponent(id)}/history${suffix}`);
  },
  nodeLogs: (id: string, limit = 200) =>
    api<AgentLogEntry[]>(
      `/api/nodes/${encodeURIComponent(id)}/logs?limit=${encodeURIComponent(String(limit))}`,
    ),

  // --- Settings ---
  settings: () => api<SettingsResponse>('/api/settings'),
  generateAgentInstall: (body: GenerateAgentInstallRequest) =>
    postJson<GenerateAgentInstallResponse>('/api/settings/agents/install', body),
  deleteAgent: (id: string, body: ReauthPayload) =>
    deleteJson<SettingsActionResponse>(`/api/settings/agents/${encodeURIComponent(id)}`, body),
  agentUpdate: (id: string, signal?: AbortSignal) =>
    api<AgentUpdateView>(
      `/api/settings/agents/${encodeURIComponent(id)}/update`,
      signal ? { signal } : undefined,
    ),
  startAgentUpdate: (id: string) =>
    postJson<AgentUpdateView>(`/api/settings/agents/${encodeURIComponent(id)}/update`, {}),
  updateServer: (body: StartServerUpdateRequest) =>
    postJson<StartServerUpdateResponse>('/api/settings/update/server', body),
  serverUpdateLog: (offset = 0) => {
    const params = new URLSearchParams({ offset: String(offset) });
    return api<ServerUpdateLogResponse>(`/api/settings/update/server/log?${params.toString()}`);
  },

  // --- Account / security ---
  twoFactorStart: () => postJson<TwoFactorSetupResponse>('/api/settings/2fa/start', {}),
  twoFactorEnable: (body: EnableTwoFactorRequest) =>
    postJson<SettingsActionResponse>('/api/settings/2fa/enable', body),
  twoFactorDisable: (body: DisableTwoFactorRequest) =>
    postJson<SettingsActionResponse>('/api/settings/2fa/disable', body),
  confirmSettings: (body: ReauthPayload) =>
    postJson<SettingsActionResponse>('/api/settings/confirm', body),
  confirmSettingsPasskeyStart: () =>
    postJson<PasskeyAuthenticationOptions>('/api/settings/confirm/passkey/start', {}),
  confirmSettingsPasskeyFinish: (body: PasskeyCredentialResponse) =>
    postJson<SettingsActionResponse>('/api/settings/confirm/passkey/finish', body),
  passkeyRegistrationStart: (body: StartPasskeyRegistrationRequest) =>
    postJson<PasskeyRegistrationOptions>('/api/settings/passkeys/register/start', body),
  passkeyRegistrationFinish: (body: PasskeyCredentialResponse) =>
    postJson<PasskeySummary>('/api/settings/passkeys/register/finish', body),
  deletePasskey: (id: string, body: ReauthPayload) =>
    deleteJson<SettingsActionResponse>(`/api/settings/passkeys/${encodeURIComponent(id)}`, body),
  changePassword: (body: ChangePasswordRequest) =>
    postJson<SettingsActionResponse>('/api/settings/password', body),

  // --- Alerts ---
  alertSettings: () => api<AlertSettingsResponse>('/api/settings/alerts'),
  updateAlertSettings: (body: UpdateAlertSettingsRequest) =>
    postJson<AlertSettingsResponse>('/api/settings/alerts', body),

  // --- Per-node token refresh ---
  refreshNodeToken: (id: string, body: RefreshNodeTokenRequest) =>
    postJson<NodeTokenRefreshResponse>(`/api/nodes/${encodeURIComponent(id)}/refresh-token`, body),
  updateNodeServiceMetadata: (id: string, body: UpdateNodeServiceMetadataRequest) =>
    postJson<SettingsActionResponse>(`/api/nodes/${encodeURIComponent(id)}/service-meta`, body),
  updateNodeLocationOverride: (id: string, body: UpdateNodeLocationOverrideRequest) =>
    postJson<SettingsActionResponse>(
      `/api/nodes/${encodeURIComponent(id)}/location-override`,
      body,
    ),

  // --- Audit & Login ---
  auditLog: (limit = 100) => {
    const params = new URLSearchParams({ limit: String(limit) });
    return api<AuditLogEntry[]>(`/api/audit-log?${params.toString()}`);
  },
  lastLogin: () => api<LastLoginInfo>('/api/auth/last-login'),
};
