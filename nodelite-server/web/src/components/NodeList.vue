<script setup lang="ts">
import { computed, onMounted, onUnmounted, ref } from 'vue';
import { useI18n } from 'vue-i18n';
import {
  gridColumnCount,
  gridVirtualWindow,
  NODE_CARD_HEIGHT,
  NODE_GRID_GAP,
} from '@/lib/gridVirtualizer';
import type { NodeListItem } from '@/api';
import { useNodesStore } from '@/stores/nodes';
import NodeCard from './NodeCard.vue';

const { locale } = useI18n();
const nodesStore = useNodesStore();
const searchQuery = ref('');
const statusFilter = ref<'all' | 'online' | 'latency' | 'offline'>('all');
const section = ref<HTMLElement | null>(null);
const listWidth = ref(window.innerWidth);
const viewportWidth = ref(window.innerWidth);
const viewportHeight = ref(window.innerHeight);
const scrollY = ref(window.scrollY);
const sectionTop = ref(0);
let scrollFrame: number | null = null;
let resizeObserver: ResizeObserver | null = null;

function nodeStatus(node: NodeListItem): 'online' | 'latency' | 'offline' {
  if (!node.online) return 'offline';
  if (node.latency_ms != null && node.latency_ms >= 200) return 'latency';
  return 'online';
}

const filteredNodes = computed(() => {
  const query = searchQuery.value.trim().toLowerCase();
  return nodesStore.nodes.filter((node) => {
    if (statusFilter.value !== 'all' && nodeStatus(node) !== statusFilter.value) {
      return false;
    }
    if (!query) return true;
    const haystack = [
      node.identity.node_label,
      node.identity.node_id,
      node.identity.hostname,
      node.location_override_city,
      node.location_override_country,
      node.geoip_city,
      node.geoip_country,
      ...(node.identity.tags ?? []),
    ]
      .filter(Boolean)
      .join(' ')
      .toLowerCase();
    return haystack.includes(query);
  });
});

const isZh = computed(() => locale.value.startsWith('zh'));
const searchPlaceholder = computed(() =>
  isZh.value ? '搜索节点名称、ID、地区或标签…' : 'Search nodes by name, ID, location, or tag…',
);
const noMatchesText = computed(() =>
  isZh.value ? '没有符合筛选条件的节点。' : 'No nodes match the current filter.',
);
const resetFilterLabel = computed(() => (isZh.value ? '重置筛选' : 'Reset'));

const columns = computed(() => gridColumnCount(listWidth.value, viewportWidth.value));
const virtualWindow = computed(() =>
  gridVirtualWindow(
    filteredNodes.value.length,
    columns.value,
    scrollY.value - sectionTop.value,
    viewportHeight.value,
  ),
);
const visibleNodes = computed(() =>
  filteredNodes.value.slice(virtualWindow.value.startIndex, virtualWindow.value.endIndex),
);
const spacerStyle = computed(() => ({ height: `${virtualWindow.value.totalHeight}px` }));
const gridStyle = computed(() => ({
  '--node-grid-columns': String(columns.value),
  '--node-card-height': `${NODE_CARD_HEIGHT}px`,
  '--node-grid-gap': `${NODE_GRID_GAP}px`,
  transform: `translate3d(0, ${virtualWindow.value.offsetTop}px, 0)`,
}));

function measureLayout(): void {
  const element = section.value;
  if (!element) return;
  const rect = element.getBoundingClientRect();
  listWidth.value = rect.width || element.clientWidth || window.innerWidth;
  viewportWidth.value = window.innerWidth;
  viewportHeight.value = window.innerHeight;
  scrollY.value = window.scrollY;
  sectionTop.value = rect.top + window.scrollY;
}

function updateScrollPosition(): void {
  if (scrollFrame !== null) return;
  scrollFrame = window.requestAnimationFrame(() => {
    scrollFrame = null;
    scrollY.value = window.scrollY;
  });
}

onMounted(() => {
  measureLayout();
  window.addEventListener('scroll', updateScrollPosition, { passive: true });
  window.addEventListener('resize', measureLayout);
  if (typeof ResizeObserver !== 'undefined') {
    resizeObserver = new ResizeObserver(measureLayout);
    const element = section.value;
    if (element) resizeObserver.observe(element);
  }
});

onUnmounted(() => {
  window.removeEventListener('scroll', updateScrollPosition);
  window.removeEventListener('resize', measureLayout);
  resizeObserver?.disconnect();
  if (scrollFrame !== null) window.cancelAnimationFrame(scrollFrame);
});
</script>

<template>
  <section ref="section" class="nodes-section" data-test="node-list">
    <div v-if="nodesStore.nodes.length > 0" class="node-toolbar" data-test="node-list-toolbar">
      <input
        v-model="searchQuery"
        type="search"
        class="node-search"
        :placeholder="searchPlaceholder"
        :aria-label="searchPlaceholder"
        data-test="node-search-input"
      />
      <div class="node-filter-group" role="group" :aria-label="isZh ? '状态筛选' : 'Status filter'">
        <button
          v-for="option in (['all', 'online', 'latency', 'offline'] as const)"
          :key="option"
          type="button"
          class="btn btn--sm node-filter-btn"
          :class="{ 'is-active': statusFilter === option }"
          :aria-pressed="statusFilter === option"
          :data-test="`node-filter-${option}`"
          @click="statusFilter = option"
        >
          {{
            option === 'all'
              ? isZh
                ? '全部'
                : 'All'
              : option === 'online'
                ? $t('common.online')
                : option === 'latency'
                  ? $t('common.latency_warn')
                  : $t('common.offline')
          }}
        </button>
      </div>
    </div>

    <div
      v-if="filteredNodes.length > 0"
      class="node-grid-spacer"
      data-test="node-grid-spacer"
      :style="spacerStyle"
    >
      <div
        class="node-grid"
        data-test="node-grid-window"
        :data-start-index="virtualWindow.startIndex"
        :style="gridStyle"
      >
        <NodeCard v-for="node in visibleNodes" :key="node.identity.node_id" :node="node" />
      </div>
    </div>
    <div
      v-else-if="nodesStore.nodes.length > 0"
      class="nodes-empty nodes-empty--filtered"
      data-test="node-list-no-match"
    >
      <span>{{ noMatchesText }}</span>
      <button
        type="button"
        class="btn btn--subtle btn--sm"
        data-test="node-filter-reset"
        @click="
          searchQuery = '';
          statusFilter = 'all';
        "
      >
        {{ resetFilterLabel }}
      </button>
    </div>
    <p v-else class="nodes-empty" data-test="node-list-empty">
      {{ $t('common.waiting_for_data') }}
    </p>
  </section>
</template>

<style scoped>
.nodes-section {
  margin-top: 0;
}
.node-toolbar {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 12px;
  flex-wrap: wrap;
  margin-bottom: 14px;
}
.node-search {
  flex: 1 1 240px;
  max-width: 380px;
  min-width: 0;
}
.node-filter-group {
  display: flex;
  align-items: center;
  gap: 6px;
  flex-wrap: wrap;
}
.node-filter-btn.is-active {
  background: var(--accent-blue-soft);
  border-color: var(--accent-blue);
  color: var(--text-primary);
}
.nodes-empty--filtered {
  display: flex;
  align-items: center;
  gap: 10px;
}
.node-grid-spacer {
  position: relative;
  width: 100%;
}
.node-grid {
  position: absolute;
  inset: 0 0 auto;
  display: grid;
  grid-template-columns: repeat(var(--node-grid-columns), minmax(0, 1fr));
  gap: var(--node-grid-gap);
  will-change: transform;
}
.node-grid :deep(.node-card) {
  height: var(--node-card-height);
  min-height: var(--node-card-height);
}
.nodes-empty {
  color: var(--text-muted);
  font-size: 13px;
  margin: 0;
  padding: 24px 0;
}
</style>
