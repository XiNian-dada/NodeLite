/**
 * Single API entry point. Implements plan §3.5.3 verbatim:
 * - credentials: same-origin so Basic Auth + cookies flow
 * - redirect: follow + URL endpoint check identifies 2FA redirects
 * - 401 clears the auth timestamp and bounces to /logout-and-reauth
 * - non-JSON 200 is treated as an error (defensive against silent
 *   redirect/error-page HTML being parsed as JSON)
 */

import { AUTH_TIMESTAMP_KEY } from '@/auth/expiry';
import { requestStepUp } from '@/auth/stepUp';

export const VERIFY_2FA_PATH = '/verify-2fa';
export const LOGOUT_PATH = '/logout-and-reauth';
export const API_REQUEST_TIMEOUT_MS = 30_000;

export class ApiError extends Error {
  constructor(
    public readonly status: number,
    public readonly body: string,
  ) {
    super(`API error ${status}: ${body}`);
    this.name = 'ApiError';
  }
}

export class ApiTimeoutError extends Error {
  constructor() {
    super(`API request timed out after ${API_REQUEST_TIMEOUT_MS} ms`);
    this.name = 'ApiTimeoutError';
  }
}

/**
 * Thrown when the client has already initiated a full-page navigation
 * (to /verify-2fa or /logout-and-reauth). Caller should bail out of any
 * subsequent promise chain — the SPA is about to be torn down.
 */
export class ApiAbortError extends Error {
  constructor(message: string) {
    super(message);
    this.name = 'ApiAbortError';
  }
}

type ApiAttempt<T> = { kind: 'value'; value: T } | { kind: 'step-up' };

function createRequestDeadline(callerSignal?: AbortSignal) {
  const controller = new AbortController();
  const abortFromCaller = () => {
    if (callerSignal?.reason === undefined) controller.abort();
    else controller.abort(callerSignal.reason);
  };

  if (callerSignal?.aborted) abortFromCaller();
  else callerSignal?.addEventListener('abort', abortFromCaller, { once: true });

  const timeoutId = setTimeout(
    () => controller.abort(new ApiTimeoutError()),
    API_REQUEST_TIMEOUT_MS,
  );
  return {
    signal: controller.signal,
    dispose: () => {
      clearTimeout(timeoutId);
      callerSignal?.removeEventListener('abort', abortFromCaller);
    },
  };
}

function abortReason(signal: AbortSignal): unknown {
  return signal.reason ?? new DOMException('The operation was aborted', 'AbortError');
}

function awaitWithSignal<T>(operation: Promise<T>, signal: AbortSignal): Promise<T> {
  if (signal.aborted) return Promise.reject(abortReason(signal));

  return new Promise<T>((resolve, reject) => {
    const cleanup = () => signal.removeEventListener('abort', onAbort);
    const onAbort = () => {
      cleanup();
      reject(abortReason(signal));
    };
    signal.addEventListener('abort', onAbort, { once: true });
    operation.then(
      (value) => {
        cleanup();
        resolve(value);
      },
      (error: unknown) => {
        cleanup();
        reject(error);
      },
    );
  });
}

async function performRequest<T>(
  path: string,
  init: RequestInit | undefined,
  afterConfirmation: boolean,
): Promise<ApiAttempt<T>> {
  const deadline = createRequestDeadline(init?.signal ?? undefined);
  try {
    const res = await awaitWithSignal(
      fetch(path, {
        ...init,
        signal: deadline.signal,
        credentials: 'same-origin',
        redirect: 'follow',
        headers: { Accept: 'application/json', ...init?.headers },
      }),
      deadline.signal,
    );

    if (res.redirected && new URL(res.url).pathname === VERIFY_2FA_PATH) {
      window.location.assign(VERIFY_2FA_PATH);
      throw new ApiAbortError('redirecting to verify-2fa');
    }

    if (res.status === 401) {
      try {
        window.localStorage.removeItem(AUTH_TIMESTAMP_KEY);
      } catch {
        /* localStorage unavailable — fall through to redirect anyway */
      }
      window.location.assign(LOGOUT_PATH);
      throw new ApiAbortError('redirecting to logout-and-reauth');
    }

    if (res.status === 428 && !afterConfirmation && !path.startsWith('/api/settings/confirm')) {
      return { kind: 'step-up' };
    }

    if (!res.ok) {
      const body = await awaitWithSignal(res.text(), deadline.signal);
      throw new ApiError(res.status, body);
    }

    const ct = res.headers.get('content-type') ?? '';
    if (!ct.includes('application/json')) {
      throw new ApiError(res.status, `unexpected content-type: ${ct}`);
    }

    const value = await awaitWithSignal(res.json() as Promise<T>, deadline.signal);
    return { kind: 'value', value };
  } finally {
    deadline.dispose();
  }
}

export async function api<T>(
  path: string,
  init?: RequestInit,
  afterConfirmation = false,
): Promise<T> {
  const attempt = await performRequest<T>(path, init, afterConfirmation);
  if (attempt.kind === 'value') return attempt.value;
  if (!(await requestStepUp())) throw new ApiAbortError('settings confirmation cancelled');
  return api<T>(path, init, true);
}
