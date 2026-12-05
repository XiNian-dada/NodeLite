import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { mount, flushPromises } from '@vue/test-utils';
import type { VueWrapper } from '@vue/test-utils';
import { createApp, defineComponent, h } from 'vue';
import { setupI18n, getI18n, __resetI18nForTest } from '@/i18n';
import { apiClient } from '@/api';
import { ApiError } from '@/api/client';
import { makeSettings } from '@/api/__fixtures__/nodes';
import ServerUpdateCard from './ServerUpdateCard.vue';

vi.mock('@/api', async () => {
  const actual = await vi.importActual<typeof import('@/api')>('@/api');
  return {
    ...actual,
    apiClient: { ...actual.apiClient, updateServer: vi.fn(), serverUpdateLog: vi.fn() },
  };
});

const mockUpdate = vi.mocked(apiClient.updateServer);
const mockUpdateLog = vi.mocked(apiClient.serverUpdateLog);
const mountedWrappers: VueWrapper[] = [];

const FAKE_DICT = {
  en: {
    'settings.version.title': 'Version & Updates',
    'settings.version.current': 'Current version',
    'settings.version.repository': 'Repository',
    'settings.version.public_url': 'Public URL',
    'settings.version.listen': 'Listen',
    'settings.version.check_updates': 'Check updates',
    'settings.version.view_update_log': 'View update log',
    'settings.version.open_release': 'Releases',
    'settings.version.checking': 'Checking…',
    'settings.version.update_available': 'New: {version}',
    'settings.version.up_to_date': 'Up to date: {version}',
    'settings.version.check_failed': 'Check failed: {error}',
    'settings.version.manual_update_note_2fa': 'Enter code',
    'settings.version.manual_update_note_password': 'Enter password',
    'settings.version.update_now': 'Update now',
    'settings.version.update_mode': 'Update channel',
    'settings.version.stable': 'Stable',
    'settings.version.test': 'Test release',
    'settings.version.update_mode_note': 'Choose release channel',
    'settings.version.no_test_release': 'No test release',
    'settings.version.update_starting': 'Starting…',
    'settings.version.update_started': 'Started',
    'settings.version.update_failed': 'Failed: {error}',
    'settings.version.console_title': 'Server Update Console',
    'settings.version.console_subtitle': 'Live installer output',
    'settings.version.console_refresh': 'Refresh',
    'settings.version.console_close': 'Close',
    'settings.version.console_status_idle': 'Idle',
    'settings.version.console_status_waiting': 'Launching',
    'settings.version.console_status_running': 'Streaming',
    'settings.version.console_status_success': 'Completed',
    'settings.version.console_status_retrying': 'Reconnecting',
    'settings.version.console_status_error': 'Failed',
    'settings.version.console_empty': 'No update log loaded yet.',
    'settings.version.console_preparing': 'Preparing update request…',
    'settings.version.console_connecting': 'Connecting to live update log…',
    'settings.version.console_failed_to_start': 'The update process did not start successfully.',
    'settings.version.console_loaded': 'Loaded {size} of update output',
    'settings.version.console_fetch_failed': 'Log stream unavailable: {error}',
    'settings.version.console_following': 'Following latest output',
    'settings.version.console_paused': 'Scroll to the bottom to resume following',
    'settings.summary.version': 'Current Version',
    'settings.password.current': 'Current password',
    'settings.security.verification_code': '6-digit code',
  },
  'zh-CN': {},
};

const Stub = defineComponent({ render: () => h('div') });

type GithubReleaseFixture = {
  tag_name: string;
  draft?: boolean;
  prerelease?: boolean;
  published_at?: string;
};

// fetch routes: ui-i18n.json → dict; api.github.com → release list.
function routedFetch(releases: GithubReleaseFixture[] | { fail: true }) {
  return vi.fn().mockImplementation((url: string) => {
    if (String(url).includes('ui-i18n.json')) {
      return Promise.resolve({
        ok: true,
        status: 200,
        json: () => Promise.resolve(FAKE_DICT),
      } as unknown as Response);
    }
    if ('fail' in releases)
      return Promise.resolve({ ok: false, status: 503 } as unknown as Response);
    return Promise.resolve({
      ok: true,
      status: 200,
      json: () => Promise.resolve(releases),
    } as unknown as Response);
  });
}

async function mountCard(
  over = {},
  releases: GithubReleaseFixture[] | { fail: true } = [{ tag_name: 'v2.3.0' }],
) {
  vi.stubGlobal('fetch', routedFetch(releases));
  const dummy = createApp(Stub);
  await setupI18n(dummy);
  const settings = makeSettings({
    server_version: '2.3.0',
    repository: 'https://github.com/o/r',
    ...over,
  });
  const wrapper = mount(ServerUpdateCard, {
    props: { settings },
    global: { plugins: [getI18n()] },
  });
  mountedWrappers.push(wrapper);
  return wrapper;
}

describe('ServerUpdateCard', () => {
  it('times out a hanging release check and re-enables its button', async () => {
    vi.useFakeTimers();
    const wrapper = await mountCard();
    const fetchMock = routedFetch([]);
    vi.stubGlobal('fetch', fetchMock);
    const controller = new AbortController();
    vi.spyOn(AbortSignal, 'timeout').mockImplementation(() => {
      setTimeout(() => controller.abort(new DOMException('Timed out', 'TimeoutError')), 10_000);
      return controller.signal;
    });
    fetchMock.mockImplementation(
      (_url: string, init?: RequestInit) =>
        new Promise((_resolve, reject) => {
          init?.signal?.addEventListener('abort', () => reject(init.signal?.reason));
        }),
    );
    const button = wrapper.find('[data-test="check-update"]');
    await button.trigger('click');
    expect(button.attributes('disabled')).toBeDefined();
    await vi.advanceTimersByTimeAsync(10_000);
    await flushPromises();
    expect(button.attributes('disabled')).toBeUndefined();
    expect(wrapper.text()).toContain('Check failed');
    vi.restoreAllMocks();
    vi.useRealTimers();
  });

  beforeEach(() => {
    __resetI18nForTest();
    mockUpdate.mockReset();
    mockUpdateLog.mockReset();
  });
  afterEach(() => {
    mountedWrappers.splice(0).forEach((wrapper) => wrapper.unmount());
    __resetI18nForTest();
    vi.unstubAllGlobals();
    vi.clearAllMocks();
  });

  it('shows the current version', async () => {
    const wrapper = await mountCard();
    expect(wrapper.find('[data-test="server-version"]').text()).toBe('2.3.0');
  });

  it('check-update reports up-to-date for an equal latest tag', async () => {
    const wrapper = await mountCard({}, [{ tag_name: 'v2.3.0' }]);
    await wrapper.find('[data-test="check-update"]').trigger('click');
    await flushPromises();
    expect(wrapper.find('[data-test="settings-message"]').text()).toContain('Up to date: 2.3.0');
  });

  it('check-update reports a newer release', async () => {
    const wrapper = await mountCard({}, [{ tag_name: 'v2.4.0' }]);
    await wrapper.find('[data-test="check-update"]').trigger('click');
    await flushPromises();
    expect(wrapper.find('[data-test="settings-message"]').text()).toContain('New: 2.4.0');
  });

  it('check-update skips prereleases and reports the newest stable tag', async () => {
    const wrapper = await mountCard({}, [
      { tag_name: 'v2.5.0-rc.1', prerelease: true },
      { tag_name: 'v2.4.0-test' },
      { tag_name: 'v2.3.1' },
    ]);
    await wrapper.find('[data-test="check-update"]').trigger('click');
    await flushPromises();
    expect(wrapper.find('[data-test="settings-message"]').text()).toContain('New: 2.3.1');
  });

  it('check-update does not offer prerelease-only updates', async () => {
    const wrapper = await mountCard({}, [
      { tag_name: 'v2.4.0-rc.1', prerelease: true },
      { tag_name: 'v2.4.0-test' },
    ]);
    await wrapper.find('[data-test="check-update"]').trigger('click');
    await flushPromises();
    expect(wrapper.find('[data-test="settings-message"]').text()).toContain('Up to date: 2.3.0');
  });

  it('offers stable channel when running an RC of the same version', async () => {
    const wrapper = await mountCard({ server_version: '2.3.0-rc.2' }, [
      { tag_name: 'v2.3.0', prerelease: false },
    ]);
    await wrapper.find('[data-test="check-update"]').trigger('click');
    await flushPromises();
    expect(wrapper.find('[data-test="settings-message"]').text()).toContain('New: 2.3.0');
  });

  it('posts a stable server update and shows the started message', async () => {
    mockUpdate.mockResolvedValueOnce({ ok: true, message: '' });
    mockUpdateLog.mockResolvedValueOnce({
      exists: true,
      offset: 0,
      next_offset: 18,
      text: 'installer ready',
    });
    const wrapper = await mountCard();
    await wrapper.find('[data-test="server-update-form"]').trigger('submit');
    await flushPromises();
    expect(mockUpdate).toHaveBeenCalledWith({ mode: 'stable' });
    expect(
      wrapper.find('[data-test="server-update-form"] [data-test="settings-message"]').text(),
    ).toContain('Started');
    expect(wrapper.find('[data-test="update-console-modal"]').exists()).toBe(true);
    expect(wrapper.find('[data-test="update-console-log"]').text()).toContain('installer ready');
  });

  it('surfaces the server error message on failure', async () => {
    mockUpdate.mockRejectedValueOnce(
      new ApiError(400, JSON.stringify({ ok: false, message: 'bad password' })),
    );
    const wrapper = await mountCard();
    await wrapper.find('[data-test="server-update-form"]').trigger('submit');
    await flushPromises();
    expect(
      wrapper.find('[data-test="server-update-form"] [data-test="settings-message"]').text(),
    ).toContain('bad password');
    expect(wrapper.find('[data-test="update-console-modal"]').exists()).toBe(false);
  });

  it('selects the latest prerelease for test mode', async () => {
    mockUpdate.mockResolvedValueOnce({ ok: true, message: '' });
    const wrapper = await mountCard({}, [
      { tag_name: 'v2.4.0-rc.2', prerelease: true },
      { tag_name: 'v2.4.0-rc.1', prerelease: true },
      { tag_name: 'v2.3.0', prerelease: false },
    ]);
    await wrapper.find('[data-test="server-update-mode"]').setValue('test');
    await wrapper.find('[data-test="server-update-form"]').trigger('submit');
    await flushPromises();
    expect(mockUpdate).toHaveBeenCalledWith({ mode: 'test', release_tag: 'v2.4.0-rc.2' });
  });

  it('chooses the highest SemVer test release even when an older branch was published later', async () => {
    mockUpdate.mockResolvedValueOnce({ ok: true, message: '' });
    const wrapper = await mountCard({}, [
      { tag_name: 'v2.4.0-rc.1', prerelease: true, published_at: '2026-01-01T00:00:00Z' },
      { tag_name: 'v2.4.0-rc.2', prerelease: true, published_at: '2026-01-02T00:00:00Z' },
      { tag_name: 'v2.3.5-rc.1', prerelease: true, published_at: '2026-01-05T00:00:00Z' },
    ]);
    await wrapper.find('[data-test="server-update-mode"]').setValue('test');
    await wrapper.find('[data-test="server-update-form"]').trigger('submit');
    await flushPromises();
    expect(mockUpdate).toHaveBeenCalledWith({ mode: 'test', release_tag: 'v2.4.0-rc.2' });
  });

  it('does not offer or trigger a downgrade in test mode when running a newer RC or stable release', async () => {
    const wrapper = await mountCard({ server_version: '3.1.0-rc.9' }, [
      { tag_name: 'v3.1.0-rc.1', prerelease: true, published_at: '2026-01-02T00:00:00Z' },
    ]);
    await wrapper.find('[data-test="server-update-mode"]').setValue('test');
    await wrapper.find('[data-test="check-update"]').trigger('click');
    await flushPromises();
    expect(wrapper.find('[data-test="settings-message"]').text()).toContain(
      'Up to date: 3.1.0-rc.9',
    );

    await wrapper.find('[data-test="server-update-form"]').trigger('submit');
    await flushPromises();
    expect(mockUpdate).not.toHaveBeenCalled();
    expect(
      wrapper.find('[data-test="server-update-form"] [data-test="settings-message"]').text(),
    ).toContain('Up to date: 3.1.0-rc.9');
  });

  it('does not offer a test prerelease of the same version when already on stable', async () => {
    const wrapper = await mountCard({ server_version: '3.1.0' }, [
      { tag_name: 'v3.1.0-rc.9', prerelease: true },
    ]);
    await wrapper.find('[data-test="server-update-mode"]').setValue('test');
    await wrapper.find('[data-test="check-update"]').trigger('click');
    await flushPromises();
    expect(wrapper.find('[data-test="settings-message"]').text()).toContain('Up to date: 3.1.0');
  });

  it('starts streaming from server log_offset, joins chunks cleanly, stops polling, and emits updated', async () => {
    vi.useFakeTimers();
    try {
      mockUpdate.mockResolvedValueOnce({ ok: true, message: '', log_offset: 120 });
      mockUpdateLog
        .mockResolvedValueOnce({
          exists: true,
          offset: 120,
          next_offset: 120,
          text: '',
        })
        .mockResolvedValueOnce({
          exists: true,
          offset: 120,
          next_offset: 165,
          text: 'nodelite-update: started at 2026-12-05T06:00:00Z\ndownloading ',
        })
        .mockResolvedValueOnce({
          exists: true,
          offset: 165,
          next_offset: 230,
          text: 'release\nnodelite-update: finished exit=0 at 2026-12-05T06:00:05Z\n',
        });

      const wrapper = await mountCard();
      await wrapper.find('[data-test="server-update-form"]').trigger('submit');
      await flushPromises();
      expect(mockUpdateLog).toHaveBeenNthCalledWith(1, 120);
      expect(wrapper.find('[data-test="update-console-status"]').text()).toBe('Streaming');
      expect(wrapper.emitted('updated')).toBeUndefined();

      await vi.advanceTimersByTimeAsync(1500);
      await flushPromises();
      expect(mockUpdateLog).toHaveBeenNthCalledWith(2, 120);
      expect(wrapper.find('[data-test="update-console-status"]').text()).toBe('Streaming');

      await vi.advanceTimersByTimeAsync(1500);
      await flushPromises();
      expect(mockUpdateLog).toHaveBeenNthCalledWith(3, 165);
      expect(wrapper.find('[data-test="update-console-status"]').text()).toBe('Completed');
      expect(wrapper.find('[data-test="update-console-log"]').text()).toContain(
        'downloading release\nnodelite-update: finished exit=0',
      );
      expect(wrapper.emitted('updated')).toHaveLength(1);

      await vi.advanceTimersByTimeAsync(10_000);
      await flushPromises();
      expect(mockUpdateLog).toHaveBeenCalledTimes(3);
    } finally {
      vi.useRealTimers();
    }
  });

  it('ignores a previous run finished marker when starting an update without log_offset', async () => {
    vi.useFakeTimers();
    try {
      mockUpdate.mockResolvedValueOnce({ ok: true, message: '' });
      mockUpdateLog
        .mockResolvedValueOnce({
          exists: true,
          offset: 0,
          next_offset: 95,
          text: 'nodelite-update: started at 2026-12-04T06:00:00Z\nnodelite-update: finished exit=0 at 2026-12-04T06:00:05Z\n',
        })
        .mockResolvedValueOnce({
          exists: true,
          offset: 95,
          next_offset: 190,
          text: 'nodelite-update: started at 2026-12-05T06:00:00Z\nnodelite-update: finished exit=0 at 2026-12-05T06:00:05Z\n',
        });

      const wrapper = await mountCard();
      await wrapper.find('[data-test="server-update-form"]').trigger('submit');
      await flushPromises();
      expect(wrapper.find('[data-test="update-console-status"]').text()).toBe('Streaming');
      expect(wrapper.emitted('updated')).toBeUndefined();

      await vi.advanceTimersByTimeAsync(1500);
      await flushPromises();
      expect(wrapper.find('[data-test="update-console-status"]').text()).toBe('Completed');
      expect(wrapper.emitted('updated')).toHaveLength(1);
    } finally {
      vi.useRealTimers();
    }
  });

  it('opens the update console and fetches existing log output', async () => {
    mockUpdateLog.mockResolvedValueOnce({
      exists: true,
      offset: 0,
      next_offset: 12,
      text: 'line one',
    });
    const wrapper = await mountCard();
    await wrapper.find('[data-test="view-update-log"]').trigger('click');
    await flushPromises();
    expect(mockUpdateLog).toHaveBeenCalledWith(0);
    expect(wrapper.find('[data-test="update-console-modal"]').exists()).toBe(true);
    expect(wrapper.find('[data-test="update-console-log"]').text()).toContain('line one');
  });

  it.each([
    { exitCode: 0, status: 'Completed', className: 'update-console__status--success' },
    { exitCode: 1, status: 'Failed', className: 'update-console__status--error' },
  ])(
    'shows the result of a finished update with exit code $exitCode and stops polling',
    async ({ exitCode, status, className }) => {
      vi.useFakeTimers();
      try {
        mockUpdateLog.mockResolvedValueOnce({
          exists: true,
          offset: 0,
          next_offset: 93,
          text: `nodelite-update: started at 2026-09-25T13:47:37Z\nnodelite-update: finished exit=${exitCode} at 2026-09-25T13:47:38Z\n`,
        });
        const wrapper = await mountCard();
        await wrapper.find('[data-test="view-update-log"]').trigger('click');
        await flushPromises();
        const badge = wrapper.find('[data-test="update-console-status"]');
        expect(badge.text()).toBe(status);
        expect(badge.classes()).toContain(className);
        expect(wrapper.emitted('updated')).toBeUndefined();

        await vi.advanceTimersByTimeAsync(10_000);
        await flushPromises();
        expect(mockUpdateLog).toHaveBeenCalledTimes(1);
      } finally {
        vi.useRealTimers();
      }
    },
  );
});
