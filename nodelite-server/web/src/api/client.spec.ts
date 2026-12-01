import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { AUTH_TIMESTAMP_KEY } from '@/auth/expiry';
import { finishStepUp, stepUpOpen } from '@/auth/stepUp';
import {
  API_REQUEST_TIMEOUT_MS,
  ApiAbortError,
  ApiError,
  ApiTimeoutError,
  LOGOUT_PATH,
  VERIFY_2FA_PATH,
  api,
} from './client';

function makeResponse(init: {
  status?: number;
  ok?: boolean;
  redirected?: boolean;
  url?: string;
  body?: unknown;
  contentType?: string;
}): Response {
  const status = init.status ?? 200;
  const ok = init.ok ?? (status >= 200 && status < 300);
  const headers = new Headers();
  if (init.contentType !== undefined) {
    headers.set('content-type', init.contentType);
  }
  const bodyText = typeof init.body === 'string' ? init.body : JSON.stringify(init.body ?? null);
  return {
    status,
    ok,
    redirected: init.redirected ?? false,
    url: init.url ?? 'http://localhost/api/anything',
    headers,
    text: () => Promise.resolve(bodyText),
    json: () => Promise.resolve(init.body),
  } as unknown as Response;
}

describe('api client', () => {
  let assignSpy: ReturnType<typeof vi.fn>;
  let originalLocation: Location;
  let fetchMock: ReturnType<typeof vi.fn>;

  beforeEach(() => {
    window.localStorage.clear();
    originalLocation = window.location;
    assignSpy = vi.fn();
    Object.defineProperty(window, 'location', {
      configurable: true,
      value: { assign: assignSpy, href: originalLocation.href },
    });
    fetchMock = vi.fn();
    vi.stubGlobal('fetch', fetchMock);
  });

  afterEach(() => {
    if (stepUpOpen.value) finishStepUp(false);
    window.localStorage.clear();
    Object.defineProperty(window, 'location', {
      configurable: true,
      value: originalLocation,
    });
    vi.unstubAllGlobals();
  });

  it('redirects to /verify-2fa when fetch followed a redirect to it', async () => {
    fetchMock.mockResolvedValueOnce(
      makeResponse({
        redirected: true,
        url: 'http://localhost/verify-2fa',
        contentType: 'text/html',
      }),
    );

    await expect(api('/api/bootstrap')).rejects.toBeInstanceOf(ApiAbortError);
    expect(assignSpy).toHaveBeenCalledWith(VERIFY_2FA_PATH);
  });

  it('clears auth timestamp and redirects to logout on 401', async () => {
    window.localStorage.setItem(AUTH_TIMESTAMP_KEY, '12345');
    fetchMock.mockResolvedValueOnce(makeResponse({ status: 401, ok: false, body: 'unauthorized' }));

    await expect(api('/api/overview')).rejects.toBeInstanceOf(ApiAbortError);
    expect(window.localStorage.getItem(AUTH_TIMESTAMP_KEY)).toBeNull();
    expect(assignSpy).toHaveBeenCalledWith(LOGOUT_PATH);
  });

  it('throws ApiError for non-JSON 200 response', async () => {
    fetchMock.mockResolvedValueOnce(
      makeResponse({ contentType: 'text/html', body: '<html>...</html>' }),
    );

    await expect(api('/api/bootstrap')).rejects.toMatchObject({
      name: 'ApiError',
      status: 200,
    });
    expect(assignSpy).not.toHaveBeenCalled();
  });

  it('returns parsed JSON for a JSON 200', async () => {
    fetchMock.mockResolvedValueOnce(
      makeResponse({
        contentType: 'application/json; charset=utf-8',
        body: { hello: 'world' },
      }),
    );

    await expect(api<{ hello: string }>('/api/bootstrap')).resolves.toEqual({
      hello: 'world',
    });
  });

  it('aborts a stalled request at the total request deadline without replaying writes', async () => {
    vi.useFakeTimers();
    fetchMock.mockReturnValueOnce(new Promise<Response>(() => {}));
    const operation = api('/api/settings/alerts', { method: 'POST', body: '{}' });
    const rejection = expect(operation).rejects.toBeInstanceOf(ApiTimeoutError);
    await vi.waitFor(() => expect(fetchMock).toHaveBeenCalledOnce());
    const signal = fetchMock.mock.calls[0]?.[1]?.signal as AbortSignal;

    await vi.advanceTimersByTimeAsync(API_REQUEST_TIMEOUT_MS);
    await rejection;
    expect(signal.aborted).toBe(true);
    expect(fetchMock).toHaveBeenCalledOnce();
    expect(vi.getTimerCount()).toBe(0);
  });

  it('aborts stalled response-body parsing at the same deadline', async () => {
    vi.useFakeTimers();
    const response = makeResponse({ contentType: 'application/json', body: {} });
    response.json = () => new Promise<unknown>(() => {});
    fetchMock.mockResolvedValueOnce(response);
    const operation = api('/api/overview');
    const rejection = expect(operation).rejects.toBeInstanceOf(ApiTimeoutError);
    await vi.waitFor(() => expect(fetchMock).toHaveBeenCalledOnce());
    const signal = fetchMock.mock.calls[0]?.[1]?.signal as AbortSignal;

    await vi.advanceTimersByTimeAsync(API_REQUEST_TIMEOUT_MS);
    await rejection;
    expect(signal.aborted).toBe(true);
    expect(vi.getTimerCount()).toBe(0);
  });

  it('aborts a stalled error-body read at the same deadline', async () => {
    vi.useFakeTimers();
    const response = makeResponse({ status: 503, ok: false });
    response.text = () => new Promise<string>(() => {});
    fetchMock.mockResolvedValueOnce(response);
    const operation = api('/api/overview');
    const rejection = expect(operation).rejects.toBeInstanceOf(ApiTimeoutError);
    await vi.waitFor(() => expect(fetchMock).toHaveBeenCalledOnce());
    const signal = fetchMock.mock.calls[0]?.[1]?.signal as AbortSignal;

    await vi.advanceTimersByTimeAsync(API_REQUEST_TIMEOUT_MS);
    await rejection;
    expect(signal.aborted).toBe(true);
    expect(vi.getTimerCount()).toBe(0);
  });

  it('honors caller cancellation while fetch is pending', async () => {
    fetchMock.mockReturnValueOnce(new Promise<Response>(() => {}));
    const controller = new AbortController();
    const operation = api('/api/overview', { signal: controller.signal });
    await vi.waitFor(() => expect(fetchMock).toHaveBeenCalledOnce());
    const signal = fetchMock.mock.calls[0]?.[1]?.signal as AbortSignal;

    controller.abort();

    await expect(operation).rejects.toMatchObject({ name: 'AbortError' });
    expect(signal.aborted).toBe(true);
  });

  it('throws ApiError for non-401 error responses', async () => {
    fetchMock.mockResolvedValueOnce(makeResponse({ status: 404, ok: false, body: 'not found' }));

    await expect(api('/api/nodes/missing')).rejects.toMatchObject({
      name: 'ApiError',
      status: 404,
      body: 'not found',
    });
    expect(assignSpy).not.toHaveBeenCalled();
  });

  it('does not treat unrelated redirects as 2FA', async () => {
    fetchMock.mockResolvedValueOnce(
      makeResponse({
        redirected: true,
        url: 'http://localhost/api/overview',
        contentType: 'application/json',
        body: { ok: true },
      }),
    );

    await expect(api<{ ok: boolean }>('/api/overview')).resolves.toEqual({
      ok: true,
    });
    expect(assignSpy).not.toHaveBeenCalled();
  });

  it('exports ApiError as a thrown subclass with status + body', async () => {
    fetchMock.mockResolvedValueOnce(makeResponse({ status: 503, ok: false, body: 'down' }));

    try {
      await api('/api/overview');
      throw new Error('expected throw');
    } catch (e) {
      expect(e).toBeInstanceOf(ApiError);
      const err = e as ApiError;
      expect(err.status).toBe(503);
      expect(err.body).toBe('down');
    }
  });

  it('prompts after a sensitive write returns 428 and retries after confirmation', async () => {
    fetchMock.mockResolvedValueOnce(
      makeResponse({ status: 428, ok: false, body: { message: 'reauth_required' } }),
    );
    fetchMock.mockResolvedValueOnce(
      makeResponse({ contentType: 'application/json', body: { ok: true } }),
    );
    const operation = api<{ ok: boolean }>('/api/settings/alerts', { method: 'POST', body: '{}' });
    await vi.waitFor(() => expect(stepUpOpen.value).toBe(true));
    finishStepUp(true);
    await expect(operation).resolves.toEqual({ ok: true });
    expect(fetchMock).toHaveBeenCalledTimes(2);
    expect(fetchMock.mock.calls[0]?.[0]).toBe('/api/settings/alerts');
    expect(fetchMock.mock.calls[1]?.[0]).toBe('/api/settings/alerts');
  });

  it('does not retry a sensitive write when confirmation is cancelled', async () => {
    fetchMock.mockResolvedValueOnce(makeResponse({ status: 428, ok: false }));
    const operation = api('/api/settings/alerts', { method: 'POST', body: '{}' });
    await vi.waitFor(() => expect(stepUpOpen.value).toBe(true));
    finishStepUp(false);
    await expect(operation).rejects.toBeInstanceOf(ApiAbortError);
    expect(fetchMock).toHaveBeenCalledTimes(1);
  });
});
