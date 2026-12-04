<script setup lang="ts">
import { computed, ref } from 'vue';
import { useI18n } from 'vue-i18n';
import type { SettingsResponse } from '@/api';

const props = defineProps<{ settings: SettingsResponse }>();
const { t } = useI18n();
const copiedWhich = ref<'server' | 'agent' | null>(null);

async function copyUpgrade(which: 'server' | 'agent', command: string): Promise<void> {
  if (!command || !navigator.clipboard) return;
  try {
    await navigator.clipboard.writeText(command);
    copiedWhich.value = which;
    window.setTimeout(() => {
      if (copiedWhich.value === which) copiedWhich.value = null;
    }, 2000);
  } catch {
    /* clipboard unavailable */
  }
}

const rows = computed(() => [
  { label: t('settings.ops.config'), value: props.settings.config_path },
  { label: t('settings.ops.registry'), value: props.settings.registry_path },
  { label: t('settings.ops.history'), value: props.settings.history_db_path },
  { label: t('settings.ops.snapshot'), value: props.settings.snapshot_path },
]);
</script>

<template>
  <article class="panel" data-test="ops-card">
    <header class="card-head">
      <span class="card-kicker">{{ t('settings.summary.operations') }}</span>
      <h2 class="card-title">{{ t('settings.ops.title') }}</h2>
    </header>
    <div class="kv">
      <template v-for="row in rows" :key="row.label">
        <span class="kv__label">{{ row.label }}</span>
        <span class="kv__value">{{ row.value }}</span>
      </template>
    </div>
    <div class="code-head">
      <p class="note">{{ t('settings.ops.server_upgrade') }}</p>
      <button
        type="button"
        class="btn btn--subtle btn--sm"
        data-test="ops-copy-server"
        @click="copyUpgrade('server', settings.updates.server_upgrade_command)"
      >
        {{ copiedWhich === 'server' ? t('settings.install.copied') : t('settings.install.copy') }}
      </button>
    </div>
    <pre class="code">{{ settings.updates.server_upgrade_command }}</pre>
    <div class="code-head">
      <p class="note">{{ t('settings.ops.agent_upgrade') }}</p>
      <button
        type="button"
        class="btn btn--subtle btn--sm"
        data-test="ops-copy-agent"
        @click="copyUpgrade('agent', settings.updates.agent_upgrade_command)"
      >
        {{ copiedWhich === 'agent' ? t('settings.install.copied') : t('settings.install.copy') }}
      </button>
    </div>
    <pre class="code">{{ settings.updates.agent_upgrade_command }}</pre>
  </article>
</template>

<style scoped>
.panel {
  background: var(--bg-card);
  border: 1px solid var(--border-soft);
  border-radius: 8px;
  padding: 16px;
}
.card-head {
  margin-bottom: 14px;
}
.card-kicker {
  display: block;
  color: var(--text-muted);
  font-size: 12px;
  margin-bottom: 4px;
}
.card-title {
  margin: 0;
  font-size: 16px;
  font-weight: 600;
}
.kv {
  display: grid;
  grid-template-columns: auto 1fr;
  gap: 10px 16px;
  font-size: 13px;
}
.kv__label {
  color: var(--text-muted);
}
.kv__value {
  color: var(--text-primary);
  text-align: right;
  word-break: break-all;
  font-variant-numeric: tabular-nums;
}
.code-head {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 8px;
  margin: 12px 0 4px;
}
.code-head .note {
  margin: 0;
}
.note {
  color: var(--text-muted);
  font-size: 12px;
  margin: 12px 0 4px;
}
.code {
  margin: 0;
  background: var(--bg-card-soft);
  border: 1px solid var(--border-soft);
  border-radius: 8px;
  padding: 10px 12px;
  font-family: ui-monospace, SFMono-Regular, Menlo, monospace;
  font-size: 12px;
  white-space: pre-wrap;
  word-break: break-all;
  color: var(--text-secondary);
}
</style>
