import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { mount } from '@vue/test-utils';
import { createApp, defineComponent, h } from 'vue';
import { setupI18n, getI18n, __resetI18nForTest } from '@/i18n';
import { makeLogEntry } from '@/api/__fixtures__/nodes';
import LogPanel from './LogPanel.vue';

const FAKE_DICT = {
  en: {
    'node.logs.empty': 'No logs yet.',
    'node.logs.loading': 'Loading agent logs…',
    'node.logs.load_failed': 'Failed: {error}',
    'node.logs.level_info': 'Info',
    'node.logs.level_warn': 'Warn',
    'node.logs.level_error': 'Error',
    'node.logs.search_placeholder': 'Filter log messages…',
    'node.logs.search_aria': 'Filter log messages',
    'node.logs.level_filter': 'Log level',
    'node.logs.no_match': 'No log entries match the current filter.',
    'common.all': 'All',
  },
  'zh-CN': { 'node.logs.empty': '暂无日志。' },
};

const Stub = defineComponent({ render: () => h('div') });

function mountPanel(props: {
  entries: ReturnType<typeof makeLogEntry>[];
  error: Error | null;
  loading?: boolean;
}) {
  return mount(LogPanel, {
    props: { loading: false, ...props },
    global: { plugins: [getI18n()] },
  });
}

describe('LogPanel', () => {
  beforeEach(async () => {
    __resetI18nForTest();
    vi.stubGlobal(
      'fetch',
      vi.fn().mockResolvedValue({
        ok: true,
        status: 200,
        json: () => Promise.resolve(FAKE_DICT),
      } as unknown as Response),
    );
    const dummy = createApp(Stub);
    await setupI18n(dummy);
  });

  afterEach(() => {
    __resetI18nForTest();
    vi.unstubAllGlobals();
  });

  it('shows a loading state before the first response', () => {
    const wrapper = mountPanel({ entries: [], error: null, loading: true });
    expect(wrapper.find('[data-test="log-loading"]').text()).toContain('Loading agent logs');
    expect(wrapper.find('[data-test="log-empty"]').exists()).toBe(false);
  });

  it('shows the empty state with no entries', () => {
    const wrapper = mountPanel({ entries: [], error: null });
    expect(wrapper.find('[data-test="log-empty"]').exists()).toBe(true);
  });

  it('shows the error state', () => {
    const wrapper = mountPanel({ entries: [], error: new Error('boom') });
    expect(wrapper.find('[data-test="log-error"]').text()).toContain('boom');
  });

  it('renders entries newest-first with level classes', () => {
    const wrapper = mountPanel({
      entries: [
        makeLogEntry({ level: 'info', message: 'first' }),
        makeLogEntry({ level: 'error', message: 'second' }),
      ],
      error: null,
    });
    const entries = wrapper.findAll('[data-test="log-entry"]');
    expect(entries).toHaveLength(2);
    // reversed → 'second' (error) first
    expect(entries[0]!.text()).toContain('second');
    expect(entries[0]!.find('.log-level').classes()).toContain('error');
    expect(entries[1]!.text()).toContain('first');
  });

  it('filters entries by level and search query', async () => {
    const wrapper = mountPanel({
      entries: [
        makeLogEntry({ level: 'info', message: 'heartbeat ok' }),
        makeLogEntry({ level: 'error', message: 'disk io timeout' }),
      ],
      error: null,
    });

    await wrapper.find('[data-test="log-level-error"]').trigger('click');
    expect(wrapper.findAll('[data-test="log-entry"]')).toHaveLength(1);
    expect(wrapper.find('[data-test="log-entry"]').text()).toContain('disk io timeout');

    await wrapper.find('[data-test="log-search-input"]').setValue('missing');
    expect(wrapper.find('[data-test="log-no-match"]').exists()).toBe(true);
  });
});
