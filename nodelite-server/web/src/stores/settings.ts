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
    error.value = null;
    try {
      data.value = await apiClient.settings();
    } catch (e) {
      if (e instanceof ApiAbortError) return;
      error.value = e instanceof Error ? e : new Error(String(e));
    }
  }

  function startLoop(): Promise<void> {
    loading.value = true;
    const loop = (async () => {
      do {
        queuedForce = false;
        await runFetch();
      } while (queuedForce);
    })().finally(() => {
      if (inFlight === loop) {
        inFlight = null;
      }
      loading.value = false;
    });
    inFlight = loop;
    return loop;
  }

  async function refresh(options?: { force?: boolean }): Promise<void> {
    if (inFlight) {
      if (options?.force) queuedForce = true;
      await inFlight;
      return;
    }
    await startLoop();
  }

  /** Alias for refresh(); pages call this on mount for readability. */
  async function load(): Promise<void> {
    await refresh();
  }

  return { data, loading, error, load, refresh };
});
