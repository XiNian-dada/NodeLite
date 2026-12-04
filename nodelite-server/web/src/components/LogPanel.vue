<script setup lang="ts">
import { computed, ref } from 'vue';
import { useI18n } from 'vue-i18n';
import type { AgentLogEntry, LogLevel } from '@/api';

const props = defineProps<{ entries: AgentLogEntry[]; error: Error | null; loading: boolean }>();

const { t, locale } = useI18n();
const levelFilter = ref<'all' | LogLevel>('all');
const query = ref('');

const isZh = computed(() => locale.value.startsWith('zh'));

function levelLabelKey(level: LogLevel): string {
  if (level === 'warn') return 'node.logs.level_warn';
  if (level === 'error') return 'node.logs.level_error';
  return 'node.logs.level_info';
}

function fmtDateTime(value: string): string {
  const ms = Date.parse(value);
  return Number.isFinite(ms) ? new Date(ms).toLocaleString(locale.value) : value;
}

// Newest first, matching legacy renderAgentLogs (reversed).
const rows = computed(() =>
  [...props.entries].reverse().map((entry, i) => ({
    // Stable-ish key from the timestamp; index disambiguates same-ms entries.
    key: `${entry.occurred_at}#${i}`,
    level: entry.level,
    levelLabel: t(levelLabelKey(entry.level)),
    time: fmtDateTime(entry.occurred_at),
    message: entry.message,
  })),
);

const filteredRows = computed(() => {
  const q = query.value.trim().toLowerCase();
  return rows.value.filter((row) => {
    if (levelFilter.value !== 'all' && row.level !== levelFilter.value) return false;
    if (q && !row.message.toLowerCase().includes(q)) return false;
    return true;
  });
});
</script>

<template>
  <div class="log-stream" data-test="log-panel">
    <div v-if="rows.length > 0" class="log-toolbar" data-test="log-toolbar">
      <input
        v-model="query"
        type="search"
        class="log-search"
        :placeholder="isZh ? '搜索日志内容…' : 'Filter log messages…'"
        :aria-label="isZh ? '搜索日志内容' : 'Filter log messages'"
        data-test="log-search-input"
      />
      <div class="log-levels" role="group" :aria-label="isZh ? '日志级别' : 'Log level'">
        <button
          v-for="lvl in (['all', 'info', 'warn', 'error'] as const)"
          :key="lvl"
          type="button"
          class="btn btn--sm log-level-btn"
          :class="{ 'is-active': levelFilter === lvl }"
          :aria-pressed="levelFilter === lvl"
          :data-test="`log-level-${lvl}`"
          @click="levelFilter = lvl"
        >
          {{ lvl === 'all' ? (isZh ? '全部' : 'All') : t(levelLabelKey(lvl)) }}
        </button>
      </div>
    </div>

    <p v-if="loading && rows.length === 0" class="placeholder" data-test="log-loading">
      {{ t('node.logs.loading') }}
    </p>
    <p v-else-if="error" class="placeholder" data-test="log-error">
      {{ t('node.logs.load_failed', { error: error.message }) }}
    </p>
    <p v-else-if="rows.length === 0" class="placeholder" data-test="log-empty">
      {{ t('node.logs.empty') }}
    </p>
    <p v-else-if="filteredRows.length === 0" class="placeholder" data-test="log-no-match">
      {{ isZh ? '没有匹配的日志条目。' : 'No log entries match the current filter.' }}
    </p>
    <article
      v-for="row in filteredRows"
      v-else
      :key="row.key"
      class="log-entry"
      data-test="log-entry"
    >
      <div class="log-meta">
        <span class="log-level" :class="row.level">{{ row.levelLabel }}</span>
        <span class="log-time">{{ row.time }}</span>
      </div>
      <pre class="log-text">{{ row.message }}</pre>
    </article>
  </div>
</template>

<style scoped>
.log-stream {
  display: flex;
  flex-direction: column;
  gap: 8px;
}
.log-toolbar {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 10px;
  flex-wrap: wrap;
  margin-bottom: 4px;
}
.log-search {
  flex: 1 1 220px;
  max-width: 340px;
  min-width: 0;
}
.log-levels {
  display: flex;
  align-items: center;
  gap: 6px;
  flex-wrap: wrap;
}
.log-level-btn.is-active {
  background: var(--accent-blue-soft);
  border-color: var(--accent-blue);
  color: var(--text-primary);
}
.placeholder {
  color: var(--text-muted);
  font-size: 13px;
  padding: 24px;
  margin: 0;
}
.log-entry {
  background: var(--bg-card);
  border: 1px solid var(--border-soft);
  border-radius: 12px;
  padding: 10px 14px;
}
.log-meta {
  display: flex;
  align-items: center;
  gap: 10px;
  margin-bottom: 4px;
  font-size: 12px;
  color: var(--text-muted);
}
.log-level {
  display: inline-flex;
  align-items: center;
  padding: 2px 8px;
  border-radius: 999px;
  font-weight: 500;
  background: var(--bg-card-soft);
  color: var(--text-secondary);
}
.log-level.warn {
  color: var(--accent-yellow);
  background: var(--accent-yellow-soft);
}
.log-level.error {
  color: var(--accent-red);
  background: var(--accent-red-soft);
}
.log-text {
  margin: 0;
  font-family: ui-monospace, SFMono-Regular, Menlo, monospace;
  font-size: 12px;
  white-space: pre-wrap;
  word-break: break-word;
  color: var(--text-primary);
}
</style>
