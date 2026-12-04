import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { mount } from '@vue/test-utils';
import { createApp, defineComponent, h, reactive } from 'vue';
import { setupI18n, getI18n, __resetI18nForTest } from '@/i18n';
import type { InspectionSettingsView } from '@/api';
import { viewToDraft } from '@/lib/alertsDraft';
import { makeAlertSettingsView } from '@/api/__fixtures__/nodes';
import InspectionCard from './InspectionCard.vue';

const FAKE_DICT = {
  en: {
    'alerts.channel.smtp': 'Email',
    'alerts.channel.webhook': 'Webhook',
    'common.not_available': 'n/a',
    'settings.disabled': 'Disabled',
    'alerts.rules.enabled': 'Enabled',
    'alerts.inspection.title': 'Daily Inspection',
    'alerts.inspection.enabled': 'Enable Daily Inspection',
    'alerts.inspection.schedule': 'Schedule & Window',
    'alerts.inspection.delivery': 'Delivery channels',
    'alerts.channel.configure': 'Configure',
    'alerts.modal.done': 'Done',
    'alerts.modal.cancel': 'Cancel',
  },
  'zh-CN': {},
};
const Stub = defineComponent({ render: () => h('div') });

function mountCard(inspection: InspectionSettingsView) {
  return mount(InspectionCard, {
    props: { modelValue: inspection, 'onUpdate:modelValue': () => {} },
    global: { plugins: [getI18n()] },
  });
}

describe('InspectionCard', () => {
  beforeEach(async () => {
    __resetI18nForTest();
    vi.stubGlobal(
      'fetch',
      vi.fn().mockResolvedValue({ ok: true, status: 200, json: () => Promise.resolve(FAKE_DICT) } as unknown as Response),
    );
    await setupI18n(createApp(Stub));
  });

  afterEach(() => {
    __resetI18nForTest();
    vi.unstubAllGlobals();
  });

  it('binds numeric fields back as numbers in modal on confirm and discards on cancel', async () => {
    const inspection = reactive(viewToDraft(makeAlertSettingsView()).inspection);
    const wrapper = mountCard(inspection);
    expect(wrapper.find('[data-test="open-inspection-config"]').exists()).toBe(true);

    // Open modal and cancel without saving
    await wrapper.find('[data-test="open-inspection-config"]').trigger('click');
    expect(wrapper.find('[data-test="inspection-modal"]').exists()).toBe(true);
    expect(wrapper.find('[data-test="inspection-lookback"]').attributes('max')).toBe('336');
    expect(wrapper.find('[data-test="inspection-offline-grace"]').attributes('max')).toBe('20160');
    await wrapper.find('[data-test="inspection-lookback"]').setValue('72');
    expect(inspection.lookback_hours).toBe(24);
    await wrapper.find('[data-test="inspection-modal-cancel-btn"]').trigger('click');
    expect(wrapper.find('[data-test="inspection-modal"]').exists()).toBe(false);
    expect(inspection.lookback_hours).toBe(24);

    // Open modal again and confirm
    await wrapper.find('[data-test="open-inspection-config"]').trigger('click');
    expect(wrapper.find('[data-test="inspection-modal-close"]').attributes('type')).toBe('submit');
    await wrapper.find('[data-test="inspection-lookback"]').setValue('48');
    await wrapper.find('[data-test="inspection-cpu-warn"]').setValue('70');
    await wrapper.find('[data-test="inspection-form"]').trigger('submit');
    expect(wrapper.find('[data-test="inspection-modal"]').exists()).toBe(false);
    expect(inspection.lookback_hours).toBe(48);
    expect(typeof inspection.lookback_hours).toBe('number');
    expect(inspection.cpu_warn_percent).toBe(70);
  });

  it('blocks closing modal when numeric fields are cleared or local_time is invalid', async () => {
    const inspection = reactive(viewToDraft(makeAlertSettingsView()).inspection);
    const wrapper = mountCard(inspection);
    await wrapper.find('[data-test="open-inspection-config"]').trigger('click');

    await wrapper.find('[data-test="inspection-lookback"]').setValue('');
    await wrapper.find('[data-test="inspection-form"]').trigger('submit');
    expect(wrapper.find('[data-test="inspection-modal"]').exists()).toBe(true);
    expect(inspection.lookback_hours).toBe(24);

    await wrapper.find('[data-test="inspection-lookback"]').setValue('24');
    await wrapper.find('[data-test="inspection-local-time"]').setValue('25:99');
    await wrapper.find('[data-test="inspection-form"]').trigger('submit');
    expect(wrapper.find('[data-test="inspection-modal"]').exists()).toBe(true);
    expect(inspection.local_time).toBe('09:00');
  });

  it('toggles delivery channels through DeliveryCheckboxes in modal', async () => {
    const inspection = reactive(
      viewToDraft(makeAlertSettingsView({ inspection: { delivery: ['smtp'] } })).inspection,
    );
    const wrapper = mountCard(inspection);
    await wrapper.find('[data-test="open-inspection-config"]').trigger('click');
    await wrapper.find('[data-test="delivery-webhook"]').setValue(true);
    expect(inspection.delivery).toEqual(['smtp']);
    await wrapper.find('[data-test="inspection-form"]').trigger('submit');
    expect(inspection.delivery).toEqual(['smtp', 'webhook']);
  });

  it('collapses details while disabled and opens config modal after enabling', async () => {
    const inspection = reactive(
      viewToDraft(makeAlertSettingsView({ inspection: { enabled: false } })).inspection,
    );
    const wrapper = mountCard(inspection);

    expect(wrapper.find('[data-test="inspection-collapsed"]').text()).toContain('09:00');
    expect(wrapper.find('[data-test="open-inspection-config"]').exists()).toBe(false);

    await wrapper.find('[data-test="inspection-enabled"]').setValue(true);
    expect(wrapper.find('[data-test="open-inspection-config"]').exists()).toBe(true);

    await wrapper.find('[data-test="open-inspection-config"]').trigger('click');
    expect(wrapper.find('[data-test="inspection-form"]').exists()).toBe(true);
  });
});
