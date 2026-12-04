import { defineStore } from 'pinia';
import { ref, shallowRef } from 'vue';
import { apiClient, type SettingsResponse } from '@/api';
import { ApiAbortError } from '@/api/client';

/**
 * Global server settings (GET /api/settings) — shared by the Settings and
 * Account pages and the NodeDetail per-node settings tab.
 */
export const useSettingsStore = defineStore('settings', () => {
  const data = shallowRef<SettingsResponse | null>(null);
  const loading = ref(false);
  const error = ref<Error | null>(null);
  let inFlight: Promise<void> | null = null;
  let queuedForce = false;

  async function runFetch(): Promise<void> {
    loading.value = true;
    error.value = null;
    try {
      data.value = await apiClient.settings();
    } catch (e) {
      if (e instanceof ApiAbortError) return;
      error.value = e instanceof Error ? e : new Error(String(e));
    } finally {
      loading.value = false;
    }
  }

  async function refresh(options?: { force?: boolean }): Promise<void> {
    if (inFlight) {
      if (options?.force) queuedForce = true;
      await inFlight;
      if (!queuedForce) return;
    }
    do {
      queuedForce = false;
      inFlight = runFetch().finally(() => {
        inFlight = null;
      });
      await inFlight;
    } while (queuedForce);
  }

  /** Alias for refresh(); pages call this on mount for readability. */
  async function load(): Promise<void> {
    await refresh();
  }

  return { data, loading, error, load, refresh };
});
