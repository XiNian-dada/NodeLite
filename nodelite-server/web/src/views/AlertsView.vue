<script setup lang="ts">
import { computed, onMounted, onUnmounted, reactive, ref } from 'vue';
import { onBeforeRouteLeave } from 'vue-router';
import { useI18n } from 'vue-i18n';
import AppLayout from '@/components/AppLayout.vue';
import AlertOverviewCard from '@/components/AlertOverviewCard.vue';
import SmtpChannelCard from '@/components/SmtpChannelCard.vue';
import WebhookChannelCard from '@/components/WebhookChannelCard.vue';
import InspectionCard from '@/components/InspectionCard.vue';
import RuleList from '@/components/RuleList.vue';
import PreviewCard from '@/components/PreviewCard.vue';
import SettingsMessage from '@/components/SettingsMessage.vue';
import { ApiAbortError } from '@/api/client';
import { messageFromError } from '@/lib/apiError';
import { draftToPayload, emptyAlertsConfig, viewToDraft } from '@/lib/alertsDraft';
import { useAlertsStore } from '@/stores/alerts';

const { t, locale } = useI18n();
const store = useAlertsStore();

// The reactive draft is the single source of truth (no DOM-as-state). Seeded
// from the cached config, then from each load unless the user has edited it, and
// re-seeded after each successful save.
const draft = reactive(emptyAlertsConfig());
const message = reactive<{ state: 'ok' | 'error' | null; text: string }>({ state: null, text: '' });
const deliveryOpen = ref(true);
const inspectionOpen = ref(true);

const draftReady = ref(false);
const seededSnapshot = ref('');

// The server replaces the whole config on save, so an unseeded draft would wipe it,
// and after a failed load the draft cannot be trusted to reflect the server.
const canSave = computed(() => draftReady.value && !store.saving && !store.error);

function seedDraft(): void {
  if (!store.config) return;
  Object.assign(draft, viewToDraft(store.config));
  seededSnapshot.value = JSON.stringify(draft);
  draftReady.value = true;
}

const dirty = computed(() => draftReady.value && JSON.stringify(draft) !== seededSnapshot.value);
const isZh = computed(() => locale.value.startsWith('zh'));

function isDraftDirty(): boolean {
  return dirty.value;
}

function resetDraft(): void {
  seedDraft();
  message.state = null;
  message.text = '';
}

function onBeforeUnload(event: BeforeUnloadEvent): void {
  if (!dirty.value) return;
  event.preventDefault();
  event.returnValue = '';
}

onBeforeRouteLeave(() => {
  if (!dirty.value) return true;
  const prompt = isZh.value
    ? '告警配置有未保存的更改，确定要离开吗？'
    : 'You have unsaved alert changes. Leave without saving?';
  return window.confirm(prompt);
});

seedDraft();

async function loadConfig(): Promise<void> {
  await store.load();
  if (!isDraftDirty()) seedDraft();
}

onMounted(() => {
  void loadConfig();
  window.addEventListener('beforeunload', onBeforeUnload);
});

onUnmounted(() => {
  window.removeEventListener('beforeunload', onBeforeUnload);
});

async function save(): Promise<void> {
  if (!canSave.value) return;
  message.state = null;
  message.text = t('alerts.saving');
  try {
    await store.save(draftToPayload(draft));
    seedDraft();
    message.state = 'ok';
    message.text = t('alerts.saved');
  } catch (e) {
    if (e instanceof ApiAbortError) {
      message.text = '';
      return;
    }
    message.state = 'error';
    message.text = t('alerts.save_failed', { error: messageFromError(e, 'unknown') });
  }
}
</script>

<template>
  <AppLayout>
    <template #title>
      <h1 class="page-heading">{{ t('alerts.heading') }}</h1>
      <p class="page-subtitle">{{ t('alerts.subtitle') }}</p>
    </template>

    <section class="alerts" data-test="alerts-view">
      <template v-if="store.config">
        <AlertOverviewCard
          :model-value="draft"
          @update:model-value="(next) => Object.assign(draft, next)"
        />

        <div class="alerts__workspace" :class="{ 'alerts__workspace--disabled': !draft.enabled }">
          <div class="alerts__main">
            <section class="alerts-section" data-test="alerts-delivery-section">
              <header class="section-head">
                <div>
                  <h2 class="section-title">{{ t('alerts.section.delivery') }}</h2>
                  <p class="section-note">{{ t('alerts.section.delivery_note') }}</p>
                </div>
                <button
                  type="button"
                  class="btn btn--subtle btn--sm section-toggle"
                  data-test="delivery-toggle"
                  @click="deliveryOpen = !deliveryOpen"
                >
                  {{ deliveryOpen ? t('common.collapse') : t('common.expand') }}
                </button>
              </header>
              <div v-show="deliveryOpen" class="alerts__grid alerts__grid--channels">
                <SmtpChannelCard v-model="draft.smtp" />
                <WebhookChannelCard v-model="draft.webhook" />
              </div>
              <button
                v-show="!deliveryOpen"
                type="button"
                class="section-summary-pill"
                data-test="delivery-collapsed-summary"
                @click="deliveryOpen = true"
              >
                <span class="summary-item">
                  <span class="summary-label">SMTP:</span>
                  <span class="summary-val">{{
                    draft.smtp.enabled
                      ? draft.smtp.host || t('alerts.rules.enabled')
                      : t('settings.disabled')
                  }}</span>
                </span>
                <span class="summary-divider">·</span>
                <span class="summary-item">
                  <span class="summary-label">Webhook:</span>
                  <span class="summary-val">{{
                    draft.webhook.enabled
                      ? draft.webhook.url || t('alerts.rules.enabled')
                      : t('settings.disabled')
                  }}</span>
                </span>
                <span class="summary-expand-hint">{{ t('common.expand') }}</span>
              </button>
            </section>

            <section class="alerts-section" data-test="alerts-inspection-section">
              <header class="section-head">
                <div>
                  <h2 class="section-title">{{ t('alerts.section.inspection') }}</h2>
                  <p class="section-note">{{ t('alerts.section.inspection_note') }}</p>
                </div>
                <button
                  type="button"
                  class="btn btn--subtle btn--sm section-toggle"
                  data-test="inspection-toggle"
                  @click="inspectionOpen = !inspectionOpen"
                >
                  {{ inspectionOpen ? t('common.collapse') : t('common.expand') }}
                </button>
              </header>
              <div v-show="inspectionOpen">
                <InspectionCard v-model="draft.inspection" />
              </div>
              <button
                v-show="!inspectionOpen"
                type="button"
                class="section-summary-pill"
                data-test="inspection-collapsed-summary"
                @click="inspectionOpen = true"
              >
                <span class="summary-item">
                  <span class="summary-label">{{ t('alerts.inspection.title') }}:</span>
                  <span class="summary-val">{{
                    draft.inspection.enabled
                      ? `${draft.inspection.local_time || '09:00'} · ${draft.inspection.lookback_hours || 24}h`
                      : t('settings.disabled')
                  }}</span>
                </span>
                <span class="summary-expand-hint">{{ t('common.expand') }}</span>
              </button>
            </section>

            <RuleList v-model="draft.rules" />
          </div>

          <aside class="alerts__aside">
            <PreviewCard :preview="store.preview" />
            <article class="save-bar panel" data-test="alerts-save-bar">
              <p v-if="dirty" class="save-bar__dirty" data-test="alerts-dirty-badge">
                {{ isZh ? '有未保存的更改' : 'Unsaved changes' }}
              </p>
              <div class="save-bar__actions">
                <button
                  type="button"
                  class="btn btn--primary"
                  :disabled="!canSave"
                  data-test="alerts-save"
                  @click="save"
                >
                  {{ t('alerts.save') }}
                </button>
                <button
                  v-if="dirty"
                  type="button"
                  class="btn btn--subtle"
                  :disabled="store.saving"
                  data-test="alerts-reset"
                  @click="resetDraft"
                >
                  {{ isZh ? '放弃更改' : 'Discard changes' }}
                </button>
                <SettingsMessage
                  v-if="store.error"
                  state="error"
                  :text="store.error.message"
                  data-test="alerts-refresh-error"
                />
                <button
                  v-if="store.error"
                  type="button"
                  class="btn btn--subtle"
                  data-test="alerts-retry-load"
                  @click="loadConfig"
                >
                  {{ t('alerts.retry_load') }}
                </button>
                <SettingsMessage :state="message.state" :text="message.text" />
              </div>
            </article>
          </aside>
        </div>
      </template>

      <SettingsMessage
        v-else-if="store.error"
        state="error"
        :text="store.error.message"
        data-test="alerts-error"
      />
      <p v-else class="placeholder" data-test="alerts-loading">
        {{ t('common.waiting_for_data') }}
      </p>
    </section>
  </AppLayout>
</template>

<style scoped>
.alerts {
  display: flex;
  flex-direction: column;
  gap: 16px;
}
.alerts__workspace {
  display: grid;
  grid-template-columns: minmax(0, 1fr) minmax(320px, 0.36fr);
  gap: 16px;
  align-items: start;
}
.alerts__workspace--disabled {
  opacity: 0.82;
}
.alerts__main,
.alerts__aside {
  min-width: 0;
  display: flex;
  flex-direction: column;
  gap: 16px;
}
.alerts__aside {
  position: sticky;
  top: 16px;
}
.alerts-section {
  display: flex;
  flex-direction: column;
  gap: 10px;
}
.section-head {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 12px;
}
.section-toggle {
  flex-shrink: 0;
}
.section-summary-pill {
  display: flex;
  align-items: center;
  gap: 10px;
  width: 100%;
  padding: 10px 14px;
  background: var(--bg-card);
  border: 1px dashed var(--border-soft);
  border-radius: var(--radius-md);
  font: inherit;
  font-size: 13px;
  color: var(--text-muted);
  text-align: left;
  cursor: pointer;
  transition:
    background-color 0.15s ease,
    border-color 0.15s ease;
}
.section-summary-pill:hover {
  background: var(--bg-card-soft);
  border-color: var(--border-strong);
}
.section-summary-pill:focus-visible {
  outline: 2px solid var(--accent-blue);
  outline-offset: 2px;
}
.summary-item {
  display: inline-flex;
  align-items: center;
  gap: 6px;
}
.summary-label {
  font-weight: 550;
  color: var(--text-secondary);
}
.summary-val {
  color: var(--text-muted);
  max-width: 280px;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}
.summary-divider {
  color: var(--border-strong);
}
.summary-expand-hint {
  margin-left: auto;
  font-size: 12px;
  color: var(--accent-blue);
  font-weight: 500;
}
.section-title {
  margin: 0;
  font-size: 15px;
  font-weight: 650;
  color: var(--text-primary);
}
.section-note {
  margin: 3px 0 0;
  color: var(--text-muted);
  font-size: 12px;
}
.alerts__grid {
  display: grid;
  grid-template-columns: repeat(auto-fit, minmax(min(100%, 320px), 1fr));
  gap: 16px;
  align-items: start;
}
.alerts__grid--channels {
  grid-template-columns: repeat(2, minmax(0, 1fr));
  align-items: stretch;
}
.panel {
  background: var(--bg-card);
  border: 1px solid var(--border-soft);
  border-radius: 8px;
  padding: 16px;
}
.save-bar {
  display: flex;
  flex-direction: column;
  gap: 14px;
}
.save-bar__dirty {
  margin: 0;
  font-size: 12px;
  font-weight: 500;
  color: var(--accent-yellow);
}
.save-bar__actions {
  display: flex;
  flex-direction: column;
  align-items: stretch;
  gap: var(--actions-gap);
}
.page-heading {
  margin: 0;
  font-size: 24px;
  font-weight: 600;
  letter-spacing: 0;
}
.page-subtitle {
  margin: 4px 0 0;
  color: var(--text-muted);
  font-size: 13px;
}
.placeholder {
  color: var(--text-muted);
  font-size: 13px;
}
@media (max-width: 760px) {
  .alerts__workspace,
  .alerts__grid--channels {
    grid-template-columns: 1fr;
  }
  .alerts__aside {
    position: static;
  }
}
</style>
