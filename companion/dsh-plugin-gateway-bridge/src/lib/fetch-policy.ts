import { BridgeStateStore, isGatewayRequestUrl } from './headers.js';

function resolveRequestUrl(input: RequestInfo | URL): string {
  if (typeof input === 'string') {
    return input;
  }
  if (input instanceof URL) {
    return input.href;
  }
  return input.url;
}

function resolveRequestRunId(input: RequestInfo | URL, init?: RequestInit): string | undefined {
  if (init?.headers) {
    const headerObj = new Headers(init.headers);
    const val = headerObj.get('x-workflow-run-id');
    if (val) return val;
  }
  if (typeof Request !== 'undefined' && input instanceof Request) {
    return input.headers.get('x-workflow-run-id') ?? undefined;
  }
  return undefined;
}

export function installScopedFetchInterceptor(store: BridgeStateStore): () => void {
  const originalFetch = globalThis.fetch;
  if (typeof originalFetch !== 'function') {
    return () => {};
  }

  let disposed = false;

  const wrappedFetch: typeof globalThis.fetch = async (
    input: RequestInfo | URL,
    init?: RequestInit,
  ): Promise<Response> => {
    if (disposed) {
      return originalFetch(input, init);
    }

    const targetUrl = resolveRequestUrl(input);
    if (!isGatewayRequestUrl(targetUrl, store.gatewayUrl)) {
      return originalFetch(input, init);
    }

    const requestRunId = resolveRequestRunId(input, init);
    const response = await originalFetch(input, init);
    store.recordResponseHeaders(response.headers, requestRunId);
    return response;
  };

  globalThis.fetch = wrappedFetch;

  return () => {
    if (disposed) {
      return;
    }
    disposed = true;
    if (globalThis.fetch === wrappedFetch) {
      globalThis.fetch = originalFetch;
    }
  };
}
