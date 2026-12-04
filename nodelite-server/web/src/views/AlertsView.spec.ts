import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { mount, flushPromises } from '@vue/test-utils';
import { createPinia, setActivePinia } from 'pinia';
import { createMemoryHistory, createRouter, RouterView, type Router } from 'vue-router';
import { createApp, defineComponent, h } from 'vue';
import { setupI18n, getI18n, __resetI18nForTest } from '@/i18n';
import { apiClient, type AlertSettingsResponse } from '@/api';
import { makeAlertSettings } from '@/api/__fixtures__/nodes';
import AlertOverviewCard from '@/components/AlertOverviewCard.vue';
import { useAlertsStore } from '@/stores/alerts';
import AlertsView from './AlertsView.vue';

vi.mock('@/api', async () => {
  const actual = await vi.importActual<typeof import('@/api')>('@/api');
  return {
    ...actual,
    apiClient: { ...actual.apiClient, alertSettings: vi.fn(), updateAlertSettings: vi.fn() },
  };
});

const mockLoad = vi.mocked(apiClient.alertSettings);
const mockSave = vi.mocked(apiClient.updateAlertSettings);

const FAKE_DICT = {
  en: {
    'alerts.heading': 'Alerts',
    'alerts.subtitle': 'sub',
    'alerts.save': 'Save',
    'alerts.retry_load': 'Retry',
    'alerts.saving': 'Saving…',
    'alerts.saved': 'Saved',
    'alerts.save_failed': 'Save failed: {error}',
    'alerts.secret.keep': 'leave blank to keep',
    'settings.disabled': 'Disabled',
    'common.not_available': 'n/a',
    'common.collapse': 'Collapse',
    'common.expand': 'Expand',
    'alerts.section.delivery': 'Delivery Channels',
    'alerts.section.delivery_note': 'Delivery note',
    'alerts.section.inspection': 'Daily Inspection',
    'alerts.section.inspection_note': 'Inspection note',
    'alerts.channel.smtp': 'SMTP',
    'alerts.channel.webhook': 'Webhook',
    'alerts.channel.configure': 'Configure',
    'alerts.channel.status_configured': 'Configured',
    'alerts.channel.status_not_configured': 'Not configured',
    'alerts.modal.done': 'Done',
    'alerts.modal.cancel': 'Cancel',
    'alerts.unsaved_changes': 'Unsaved changes',
    'alerts.discard_changes': 'Discard changes',
    'alerts.leave_confirm': 'You have unsaved alert changes. Leave without saving?',
    'alerts.inspection.schedule': 'Schedule & Window',
    'alerts.rules.enabled': 'Enabled',
    'alerts.rules.title': 'Alert Rules',
    'alerts.rules.add': 'Add rule',
    'alerts.rules.presets.add_from_preset': 'Add from template',
    'alerts.rules.presets.add_blank': 'Add custom rule',
    'alerts.preview.title': 'Preview',
    'settings.password.current': 'Current password',
    'settings.security.verification_code': 'Code',
    'common.waiting_for_data': 'Waiting…',
    'common.language': 'Language',
    'common.theme_toggle': 'Toggle theme',
    'index.nav.overview': 'Overview',
    'index.nav.settings': 'Settings',
    'index.nav.alerts': 'Alerts',
    'index.nav.account': 'Account',
  },
  'zh-CN': {},
};

const Stub = defineComponent({ render: () => h('div') });

function makeRouter(): Router {
  return createRouter({
    history: createMemoryHistory(),
    routes: [
      { path: '/', component: Stub },
      { path: '/nodes/:id', component: Stub },
      { path: '/alerts', name: 'alerts', component: AlertsView },
    ],
  });
}

describe('AlertsView', () => {
  beforeEach(async () => {
    __resetI18nForTest();
    mockLoad.mockResolvedValue(makeAlertSettings());
    mockSave.mockResolvedValue(makeAlertSettings());
    vi.stubGlobal(
      'fetch',
      vi.fn().mockResolvedValue({
        ok: true,
        status: 200,
        json: () => Promise.resolve(FAKE_DICT),
      } as unknown as Response),
    );
    await setupI18n(createApp(Stub));
  });

  afterEach(() => {
    __resetI18nForTest();
    vi.unstubAllGlobals();
    vi.clearAllMocks();
  });

  function deferredLoad() {
    let resolve: (value: AlertSettingsResponse) => void = () => {};
    let reject: (error: Error) => void = () => {};
    const promise = new Promise<AlertSettingsResponse>((res, rej) => {
      resolve = res;
      reject = rej;
    });
    mockLoad.mockReset();
    mockLoad.mockReturnValueOnce(promise);
    return { resolve, reject };
  }

  function preparePinia(cached?: AlertSettingsResponse) {
    const pinia = createPinia();
    setActivePinia(pinia);
    if (cached) {
      const store = useAlertsStore();
      store.config = cached.config;
      store.preview = cached.preview;
    }
    return pinia;
  }

  async function mountView(pinia = preparePinia()) {
    const router = makeRouter();
    await router.push('/alerts');
    await router.isReady();
    const wrapper = mount(RouterView, { global: { plugins: [pinia, router, getI18n()] } });
    await flushPromises();
    return Object.assign(wrapper, { router });
  }

  it('loads on mount and renders the editor cards', async () => {
    const wrapper = await mountView();
    expect(mockLoad).toHaveBeenCalled();
    expect(wrapper.find('[data-test="alerts-view"]').exists()).toBe(true);
    expect(wrapper.find('[data-test="alert-overview-card"]').exists()).toBe(true);
    expect(wrapper.find('[data-test="alerts-save-bar"]').exists()).toBe(true);
    expect(wrapper.find('[data-test="smtp-card"]').exists()).toBe(true);
    expect(wrapper.find('[data-test="open-smtp-config"]').exists()).toBe(true);
    expect(wrapper.find('[data-test="webhook-collapsed"]').exists()).toBe(true);
    expect(wrapper.find('[data-test="webhook-url"]').exists()).toBe(false);
    expect(wrapper.find('[data-test="inspection-card"]').exists()).toBe(true);
    expect(wrapper.find('[data-test="open-inspection-config"]').exists()).toBe(true);
    expect(wrapper.find('[data-test="rule-list"]').exists()).toBe(true);
    expect(wrapper.find('[data-test="rule-card"]').exists()).toBe(true);
    expect(wrapper.find('[data-test="preview-card"]').exists()).toBe(true);

    // Open SMTP config modal and check field
    await wrapper.find('[data-test="open-smtp-config"]').trigger('click');
    expect(wrapper.find('[data-test="smtp-host"]').exists()).toBe(true);
  });

  it('shows an error message (not an infinite spinner) when the load fails', async () => {
    const { ApiError } = await import('@/api/client');
    mockLoad.mockReset();
    mockLoad.mockRejectedValueOnce(new ApiError(503, 'service unavailable'));
    const wrapper = await mountView();
    expect(wrapper.find('[data-test="alerts-loading"]').exists()).toBe(false);
    expect(wrapper.find('[data-test="alert-overview-card"]').exists()).toBe(false);
    expect(wrapper.find('[data-test="alerts-error"]').exists()).toBe(true);
  });

  it('saves the draft without inline reauthentication and shows the saved message', async () => {
    const wrapper = await mountView();
    await wrapper.find('[data-test="alerts-save"]').trigger('click');
    await flushPromises();

    expect(mockSave).toHaveBeenCalledTimes(1);
    expect(mockSave.mock.calls[0]?.[0]).not.toHaveProperty('current_password');
    expect(wrapper.find('[data-test="settings-message"]').text()).toBe('Saved');
  });

  it('surfaces the server message when a save is rejected', async () => {
    const { ApiError } = await import('@/api/client');
    mockSave.mockReset();
    mockSave.mockRejectedValueOnce(
      new ApiError(400, JSON.stringify({ ok: false, message: 'bad code' })),
    );
    const wrapper = await mountView();
    await wrapper.find('[data-test="alerts-save"]').trigger('click');
    await flushPromises();

    const msg = wrapper.find('[data-test="settings-message"]');
    expect(msg.classes()).toContain('error');
    expect(msg.text()).toBe('Save failed: bad code');
  });

  it('toggles delivery channels and inspection sections collapse/expand', async () => {
    const wrapper = await mountView();
    const deliveryToggle = wrapper.find('[data-test="delivery-toggle"]');
    expect(deliveryToggle.text()).toBe('Collapse');
    expect(wrapper.find('[data-test="delivery-collapsed-summary"]').attributes('style')).toContain(
      'display: none',
    );

    await deliveryToggle.trigger('click');
    expect(deliveryToggle.text()).toBe('Expand');
    const deliverySummary = wrapper.find('[data-test="delivery-collapsed-summary"]');
    expect(deliverySummary.attributes('style') || '').not.toContain('display: none');
    expect(deliverySummary.element.tagName).toBe('BUTTON');
    await deliverySummary.trigger('click');
    expect(deliveryToggle.text()).toBe('Collapse');

    const inspectionToggle = wrapper.find('[data-test="inspection-toggle"]');
    expect(inspectionToggle.text()).toBe('Collapse');
    expect(
      wrapper.find('[data-test="inspection-collapsed-summary"]').attributes('style'),
    ).toContain('display: none');

    await inspectionToggle.trigger('click');
    expect(inspectionToggle.text()).toBe('Expand');
    const inspectionSummary = wrapper.find('[data-test="inspection-collapsed-summary"]');
    expect(inspectionSummary.attributes('style') || '').not.toContain('display: none');
    expect(inspectionSummary.element.tagName).toBe('BUTTON');
    await inspectionSummary.trigger('click');
    expect(inspectionToggle.text()).toBe('Collapse');
  });

  describe('draft initialization', () => {
    const cached = makeAlertSettings({ config: { enabled: true } });
    const fresher = makeAlertSettings({ config: { enabled: false, rules: [] } });

    function savedPayload() {
      return mockSave.mock.calls[0]?.[0];
    }

    it('saves the cached config, not an empty draft, while the GET is pending', async () => {
      deferredLoad();
      const wrapper = await mountView(preparePinia(cached));
      await wrapper.find('[data-test="alerts-save"]').trigger('click');
      await flushPromises();

      expect(savedPayload()?.enabled).toBe(true);
      expect(savedPayload()?.rules).toHaveLength(cached.config.rules.length);
      expect(cached.config.rules.length).toBeGreaterThan(0);
    });

    it('seeds from a load that a previous visit left in flight', async () => {
      const pinia = preparePinia();
      const get = deferredLoad();
      const pending = useAlertsStore().load();
      const wrapper = await mountView(pinia);
      get.resolve(cached);
      await pending;
      await flushPromises();

      await wrapper.find('[data-test="alerts-save"]').trigger('click');
      await flushPromises();
      expect(savedPayload()?.rules).toHaveLength(cached.config.rules.length);
    });

    it('applies a refresh to an untouched draft', async () => {
      const get = deferredLoad();
      const wrapper = await mountView(preparePinia(cached));
      get.resolve(fresher);
      await flushPromises();

      await wrapper.find('[data-test="alerts-save"]').trigger('click');
      await flushPromises();
      expect(savedPayload()?.enabled).toBe(false);
      expect(savedPayload()?.rules).toEqual([]);
    });

    it('keeps user edits when a refresh arrives', async () => {
      const get = deferredLoad();
      const wrapper = await mountView(preparePinia(cached));
      const overview = wrapper.findComponent(AlertOverviewCard);
      overview.vm.$emit('update:modelValue', { ...overview.props('modelValue'), enabled: false });
      await flushPromises();
      get.resolve(makeAlertSettings({ config: { enabled: true, rules: [] } }));
      await flushPromises();

      await wrapper.find('[data-test="alerts-save"]').trigger('click');
      await flushPromises();
      expect(savedPayload()?.enabled).toBe(false);
      expect(savedPayload()?.rules).toHaveLength(cached.config.rules.length);
    });

    it('disables saving when the refresh of a cached config fails', async () => {
      const { ApiError } = await import('@/api/client');
      const get = deferredLoad();
      const wrapper = await mountView(preparePinia(cached));
      get.reject(new ApiError(503, 'service unavailable'));
      await flushPromises();

      const save = wrapper.find('[data-test="alerts-save"]');
      expect(save.attributes('disabled')).toBeDefined();
      expect(wrapper.find('[data-test="alerts-refresh-error"]').exists()).toBe(true);
      await save.trigger('click');
      await flushPromises();
      expect(mockSave).not.toHaveBeenCalled();
    });

    it('re-enables saving after retrying a failed refresh, keeping user edits', async () => {
      const { ApiError } = await import('@/api/client');
      const get = deferredLoad();
      const wrapper = await mountView(preparePinia(cached));
      const overview = wrapper.findComponent(AlertOverviewCard);
      overview.vm.$emit('update:modelValue', { ...overview.props('modelValue'), enabled: false });
      get.reject(new ApiError(503, 'service unavailable'));
      await flushPromises();

      mockLoad.mockResolvedValueOnce(makeAlertSettings({ config: { enabled: true, rules: [] } }));
      await wrapper.find('[data-test="alerts-retry-load"]').trigger('click');
      await flushPromises();

      expect(mockLoad).toHaveBeenCalledTimes(2);
      expect(wrapper.find('[data-test="alerts-retry-load"]').exists()).toBe(false);
      expect(wrapper.find('[data-test="alerts-refresh-error"]').exists()).toBe(false);
      await wrapper.find('[data-test="alerts-save"]').trigger('click');
      await flushPromises();
      expect(savedPayload()?.enabled).toBe(false);
      expect(savedPayload()?.rules).toHaveLength(cached.config.rules.length);
    });

    it('keeps saving disabled and offers retry again when the retry fails', async () => {
      const { ApiError } = await import('@/api/client');
      const get = deferredLoad();
      const wrapper = await mountView(preparePinia(cached));
      get.reject(new ApiError(503, 'service unavailable'));
      await flushPromises();

      mockLoad.mockRejectedValueOnce(new ApiError(503, 'still down'));
      await wrapper.find('[data-test="alerts-retry-load"]').trigger('click');
      await flushPromises();

      expect(wrapper.find('[data-test="alerts-save"]').attributes('disabled')).toBeDefined();
      expect(wrapper.find('[data-test="alerts-retry-load"]').exists()).toBe(true);
    });
  });

  describe('unsaved changes protection', () => {
    it('shows dirty badge and discard button after edits, and restores baseline on discard', async () => {
      const wrapper = await mountView();
      expect(wrapper.find('[data-test="alerts-dirty-badge"]').exists()).toBe(false);
      expect(wrapper.find('[data-test="alerts-reset"]').exists()).toBe(false);

      const overview = wrapper.findComponent(AlertOverviewCard);
      const originalEnabled = overview.props('modelValue').enabled;
      overview.vm.$emit('update:modelValue', {
        ...overview.props('modelValue'),
        enabled: !originalEnabled,
      });
      await flushPromises();

      expect(wrapper.find('[data-test="alerts-dirty-badge"]').exists()).toBe(true);
      const resetBtn = wrapper.find('[data-test="alerts-reset"]');
      expect(resetBtn.exists()).toBe(true);

      await resetBtn.trigger('click');
      await flushPromises();

      expect(wrapper.find('[data-test="alerts-dirty-badge"]').exists()).toBe(false);
      expect(wrapper.find('[data-test="alerts-reset"]').exists()).toBe(false);
      expect(overview.props('modelValue').enabled).toBe(originalEnabled);
    });

    it('prompts before leaving route with unsaved changes and respects confirmation', async () => {
      const confirmSpy = vi.spyOn(window, 'confirm');
      const wrapper = await mountView();

      await wrapper.router.push('/');
      expect(confirmSpy).not.toHaveBeenCalled();
      expect(wrapper.router.currentRoute.value.path).toBe('/');

      await wrapper.router.push('/alerts');
      await flushPromises();

      const overview = wrapper.findComponent(AlertOverviewCard);
      overview.vm.$emit('update:modelValue', {
        ...overview.props('modelValue'),
        enabled: !overview.props('modelValue').enabled,
      });
      await flushPromises();

      confirmSpy.mockReturnValueOnce(false);
      await wrapper.router.push('/');
      expect(confirmSpy).toHaveBeenCalledTimes(1);
      expect(wrapper.router.currentRoute.value.path).toBe('/alerts');

      confirmSpy.mockReturnValueOnce(true);
      await wrapper.router.push('/');
      expect(confirmSpy).toHaveBeenCalledTimes(2);
      expect(wrapper.router.currentRoute.value.path).toBe('/');
    });
  });
});
