import { computed, onMounted, reactive, watch, type Ref } from 'vue';
import { apiClient, type SettingsAgentToken, type TrafficAccounting } from '@/api';
import { ApiAbortError } from '@/api/client';
import { messageFromError } from '@/lib/apiError';
import { fmtDateTime } from '@/lib/format';
import { useSettingsStore } from '@/stores/settings';

export type NodeSettingsTranslate = (
  key: string,
  named?: Record<string, number | string>,
) => string;

export interface ServiceDraft {
  serviceDate: string;
  serviceUnlimited: boolean;
  renewalPrice: string;
  trafficLimitGiB: string;
  trafficAccounting: TrafficAccounting;
  trafficThrottleMbps: string;
}

export interface LocationDraft {
  country: string;
  city: string;
  latitude: string;
  longitude: string;
}

export interface SettingsMessageState {
  state: 'ok' | 'error' | null;
  text: string;
}

export function dateInputValue(value: string | null | undefined): string {
  if (!value) return '';
  const ms = Date.parse(value);
  if (Number.isFinite(ms)) return new Date(ms).toISOString().slice(0, 10);
  return /^\d{4}-\d{2}-\d{2}/.test(value) ? value.slice(0, 10) : '';
}

export function serviceExpiresAt(value: string): string | null {
  return value ? `${value}T00:00:00Z` : null;
}

export function optionalNumber(value: string | number): number | null | undefined {
  const trimmed = String(value).trim();
  if (!trimmed) return null;
  const parsed = Number(trimmed);
  return Number.isFinite(parsed) ? parsed : undefined;
}

const BYTES_PER_GIB = 1024 ** 3;
const KBPS_PER_MBPS = 1000;

export function optionalTrafficBytes(value: string | number): number | null | undefined {
  const gib = optionalNumber(value);
  if (gib == null) return gib;
  const bytes = Math.round(gib * BYTES_PER_GIB);
  return gib > 0 && Number.isSafeInteger(bytes) ? bytes : undefined;
}

export function optionalTrafficKbps(value: string | number): number | null | undefined {
  const mbps = optionalNumber(value);
  if (mbps == null) return mbps;
  const kbps = Math.round(mbps * KBPS_PER_MBPS);
  return mbps > 0 && Number.isSafeInteger(kbps) ? kbps : undefined;
}

function gibInputValue(value: number | null | undefined): string {
  return value == null ? '' : String(value / BYTES_PER_GIB);
}

function mbpsInputValue(value: number | null | undefined): string {
  return value == null ? '' : String(value / KBPS_PER_MBPS);
}

function syncServiceDraft(agent: SettingsAgentToken | undefined, serviceDraft: ServiceDraft): void {
  serviceDraft.serviceDate = dateInputValue(agent?.service_expires_at);
  serviceDraft.serviceUnlimited = agent?.service_unlimited ?? false;
  serviceDraft.renewalPrice = agent?.renewal_price ?? '';
  serviceDraft.trafficLimitGiB = gibInputValue(agent?.traffic_limit_bytes);
  serviceDraft.trafficAccounting = agent?.traffic_accounting ?? 'bidirectional';
  serviceDraft.trafficThrottleMbps = mbpsInputValue(agent?.traffic_throttle_kbps);
}

function syncLocationDraft(
  agent: SettingsAgentToken | undefined,
  locationDraft: LocationDraft,
): void {
  locationDraft.country = agent?.location_override_country ?? '';
  locationDraft.city = agent?.location_override_city ?? '';
  locationDraft.latitude =
    agent?.location_override_latitude == null ? '' : String(agent.location_override_latitude);
  locationDraft.longitude =
    agent?.location_override_longitude == null ? '' : String(agent.location_override_longitude);
}

export function syncDraftsFromAgent(
  agent: SettingsAgentToken | undefined,
  serviceDraft: ServiceDraft,
  locationDraft: LocationDraft,
): void {
  syncServiceDraft(agent, serviceDraft);
  syncLocationDraft(agent, locationDraft);
}

function resetMessage(message: SettingsMessageState): void {
  message.state = null;
  message.text = '';
}

export function useNodeSettingsDraft(nodeId: Ref<string>, t: NodeSettingsTranslate) {
  const settingsStore = useSettingsStore();

  const message = reactive<SettingsMessageState>({ state: null, text: '' });
  const saving = reactive({ value: false });
  const serviceDraft = reactive<ServiceDraft>({
    serviceDate: '',
    serviceUnlimited: false,
    renewalPrice: '',
    trafficLimitGiB: '',
    trafficAccounting: 'bidirectional',
    trafficThrottleMbps: '',
  });
  const serviceMessage = reactive<SettingsMessageState>({
    state: null,
    text: '',
  });
  const serviceSaving = reactive({ value: false });
  const locationDraft = reactive<LocationDraft>({
    country: '',
    city: '',
    latitude: '',
    longitude: '',
  });
  const locationMessage = reactive<SettingsMessageState>({
    state: null,
    text: '',
  });
  const locationSaving = reactive({ value: false });

  const agent = computed(() => settingsStore.data?.agents.find((a) => a.node_id === nodeId.value));

  onMounted(() => {
    if (!settingsStore.data && !settingsStore.loading) {
      void settingsStore.load();
    }
  });

  const expiryLabel = computed(() => {
    const a = agent.value;
    if (!a) return '—';
    if (!a.token_expires_at) return t('node.settings.token_never_expires');
    const secs = a.token_expires_in_secs;
    if (secs == null || secs < 0) return t('node.settings.token_expired');
    const days = Math.floor(secs / 86400);
    if (days > 0) return t('node.settings.token_expires_in_days', { days });
    const hours = Math.floor(secs / 3600);
    return t('node.settings.token_expires_in_hours', { hours });
  });

  const expiryDate = computed(() => {
    const a = agent.value;
    return a?.token_expires_at ? fmtDateTime(a.token_expires_at) : null;
  });

  const automaticLocation = computed(() => {
    const a = agent.value;
    if (!a) return '—';
    const parts = [a.geoip_city, a.geoip_country].filter(Boolean);
    if (parts.length > 0) return parts.join(', ');
    if (a.geoip_latitude != null && a.geoip_longitude != null) {
      return `${a.geoip_latitude.toFixed(4)}, ${a.geoip_longitude.toFixed(4)}`;
    }
    return '—';
  });

  let lastSyncedNodeId = '';
  let serviceBaseline = '';
  let locationBaseline = '';

  function syncServiceFromAgent(value: SettingsAgentToken | undefined): void {
    syncServiceDraft(value, serviceDraft);
    serviceBaseline = JSON.stringify(serviceDraft);
  }

  function syncLocationFromAgent(value: SettingsAgentToken | undefined): void {
    syncLocationDraft(value, locationDraft);
    locationBaseline = JSON.stringify(locationDraft);
  }

  watch(
    [nodeId, agent],
    ([currentNodeId, value]) => {
      if (currentNodeId !== lastSyncedNodeId) {
        lastSyncedNodeId = currentNodeId;
        syncServiceFromAgent(value);
        syncLocationFromAgent(value);
        return;
      }
      if (JSON.stringify(serviceDraft) === serviceBaseline) {
        syncServiceFromAgent(value);
      }
      if (JSON.stringify(locationDraft) === locationBaseline) {
        syncLocationFromAgent(value);
      }
    },
    { immediate: true },
  );

  async function saveServiceMetadata(): Promise<void> {
    resetMessage(serviceMessage);
    serviceSaving.value = true;
    try {
      const renewalPrice = serviceDraft.renewalPrice.trim();
      const trafficLimitBytes = optionalTrafficBytes(serviceDraft.trafficLimitGiB);
      const trafficThrottleKbps = optionalTrafficKbps(serviceDraft.trafficThrottleMbps);
      if (trafficLimitBytes === undefined || trafficThrottleKbps === undefined) {
        serviceMessage.state = 'error';
        serviceMessage.text = t('node.settings.traffic_invalid_number');
        return;
      }
      if (trafficLimitBytes == null && trafficThrottleKbps != null) {
        serviceMessage.state = 'error';
        serviceMessage.text = t('node.settings.traffic_throttle_requires_limit');
        return;
      }
      const submitted = JSON.stringify(serviceDraft);
      const resp = await apiClient.updateNodeServiceMetadata(nodeId.value, {
        service_expires_at: serviceDraft.serviceUnlimited
          ? null
          : serviceExpiresAt(serviceDraft.serviceDate),
        service_unlimited: serviceDraft.serviceUnlimited,
        renewal_price: renewalPrice || null,
        traffic_limit_bytes: trafficLimitBytes,
        traffic_accounting: serviceDraft.trafficAccounting,
        traffic_throttle_kbps: trafficThrottleKbps,
      });
      await settingsStore.refresh({ force: true });
      if (JSON.stringify(serviceDraft) === submitted) {
        if (!settingsStore.error && agent.value) {
          syncServiceFromAgent(agent.value);
        } else {
          serviceDraft.renewalPrice = renewalPrice;
          serviceBaseline = JSON.stringify(serviceDraft);
        }
      }
      serviceMessage.state = 'ok';
      serviceMessage.text = resp.message || t('node.settings.service_meta_saved');
    } catch (e) {
      if (e instanceof ApiAbortError) {
        serviceMessage.text = '';
        return;
      }
      serviceMessage.state = 'error';
      serviceMessage.text = t('node.settings.service_meta_failed', {
        error: messageFromError(e, 'unknown'),
      });
    } finally {
      serviceSaving.value = false;
    }
  }

  async function saveLocationOverride(clear = false): Promise<void> {
    resetMessage(locationMessage);
    const latitude = clear ? null : optionalNumber(locationDraft.latitude);
    const longitude = clear ? null : optionalNumber(locationDraft.longitude);
    if (latitude === undefined || longitude === undefined) {
      locationMessage.state = 'error';
      locationMessage.text = t('node.settings.location_invalid_number');
      return;
    }

    locationSaving.value = true;
    try {
      const submitted = JSON.stringify(locationDraft);
      const country = clear ? '' : locationDraft.country.trim();
      const city = clear ? '' : locationDraft.city.trim();
      const resp = await apiClient.updateNodeLocationOverride(nodeId.value, {
        country: country || null,
        city: city || null,
        latitude,
        longitude,
      });
      await settingsStore.refresh({ force: true });
      if (JSON.stringify(locationDraft) === submitted) {
        if (!settingsStore.error && agent.value) {
          syncLocationFromAgent(agent.value);
        } else {
          locationDraft.country = country;
          locationDraft.city = city;
          if (clear) {
            locationDraft.latitude = '';
            locationDraft.longitude = '';
          }
          locationBaseline = JSON.stringify(locationDraft);
        }
      }
      locationMessage.state = 'ok';
      locationMessage.text = resp.message || t('node.settings.location_saved');
    } catch (e) {
      if (e instanceof ApiAbortError) {
        locationMessage.text = '';
        return;
      }
      locationMessage.state = 'error';
      locationMessage.text = t('node.settings.location_failed', {
        error: messageFromError(e, 'unknown'),
      });
    } finally {
      locationSaving.value = false;
    }
  }

  async function refresh(): Promise<void> {
    message.state = null;
    message.text = t('node.settings.refreshing');
    saving.value = true;
    try {
      const resp = await apiClient.refreshNodeToken(nodeId.value, {});
      await settingsStore.refresh({ force: true });
      message.state = 'ok';
      message.text = resp.message || t('node.settings.token_refreshed');
    } catch (e) {
      if (e instanceof ApiAbortError) {
        message.text = '';
        return;
      }
      message.state = 'error';
      message.text = t('node.settings.refresh_failed', { error: messageFromError(e, 'unknown') });
    } finally {
      saving.value = false;
    }
  }

  return {
    agent,
    automaticLocation,
    expiryDate,
    expiryLabel,
    locationDraft,
    locationMessage,
    locationSaving,
    message,
    refresh,
    saveLocationOverride,
    saveServiceMetadata,
    saving,
    serviceDraft,
    serviceMessage,
    serviceSaving,
  };
}
