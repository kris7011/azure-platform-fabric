import type { z } from 'zod';
import { errorEnvelope } from './contracts';

export type FailureKind = 'api' | 'network' | 'timeout' | 'contract';

/** Every failed request. `kind` says whether the platform answered at all. */
export class ApiFailure extends Error {
  readonly kind: FailureKind;
  readonly status: number | undefined;
  readonly code: string;
  readonly correlationId: string;
  readonly traceId: string;

  constructor(
    kind: FailureKind,
    message: string,
    details: { status?: number; code: string; correlationId: string; traceId: string },
  ) {
    super(message);
    this.name = 'ApiFailure';
    this.kind = kind;
    this.status = details.status;
    this.code = details.code;
    this.correlationId = details.correlationId;
    this.traceId = details.traceId;
  }

  /** The request may have been processed although no answer arrived. */
  get outcomeUnknown(): boolean {
    return this.kind !== 'api' || (this.status ?? 0) >= 500;
  }
}

export interface RequestOptions {
  method?: 'GET' | 'POST' | 'PUT';
  body?: string;
  contentType?: 'application/json' | 'application/yaml';
  headers?: Record<string, string>;
  signal?: AbortSignal | undefined;
}

export interface Reply<T> {
  data: T;
  replayed: boolean;
  correlationId: string;
  traceId: string;
}

export interface ClientOptions {
  token: () => string | undefined;
  onUnauthorized: () => void;
  timeoutMs?: number;
}

export interface ApiClient {
  request: <T>(path: string, schema: z.ZodType<T>, options?: RequestOptions) => Promise<Reply<T>>;
  get: <T>(path: string, schema: z.ZodType<T>, signal?: AbortSignal) => Promise<T>;
}

const hex = (bytes: number): string =>
  Array.from(crypto.getRandomValues(new Uint8Array(bytes)), (byte) => byte.toString(16).padStart(2, '0')).join('');

/** `crypto.randomUUID` exists only in secure contexts, which excludes a private address over HTTP. */
export function newId(): string {
  const value = hex(16);
  const variant = ((Number.parseInt(value.charAt(16), 16) & 3) | 8).toString(16);
  return [value.slice(0, 8), value.slice(8, 12), `4${value.slice(13, 16)}`, variant + value.slice(17, 20), value.slice(20)].join('-');
}

export function createClient({ token, onUnauthorized, timeoutMs = 15_000 }: ClientOptions): ApiClient {
  async function request<T>(path: string, schema: z.ZodType<T>, options: RequestOptions = {}): Promise<Reply<T>> {
    const correlationId = newId();
    const traceId = hex(16);
    const failure = (kind: FailureKind, code: string, message: string, status?: number) =>
      new ApiFailure(kind, message, { code, correlationId, traceId, ...(status === undefined ? {} : { status }) });

    const headers: Record<string, string> = {
      Accept: 'application/json',
      'X-Correlation-Id': correlationId,
      traceparent: `00-${traceId}-${hex(8)}-01`,
      ...options.headers,
    };
    if (options.contentType) headers['Content-Type'] = options.contentType;
    const bearer = token();
    if (bearer) headers['Authorization'] = `Bearer ${bearer}`;

    const deadline = AbortSignal.timeout(timeoutMs);
    const signal = options.signal ? AbortSignal.any([options.signal, deadline]) : deadline;
    let status: number;
    let replayed: boolean;
    let body: unknown;
    try {
      const response = await fetch(path, {
        method: options.method ?? 'GET',
        headers,
        signal,
        credentials: 'omit',
        redirect: 'error',
        cache: 'no-store',
        ...(options.body === undefined ? {} : { body: options.body }),
      });
      status = response.status;
      replayed = response.headers.get('Idempotency-Replayed') === 'true';
      const text = await response.text();
      try {
        body = JSON.parse(text);
      } catch {
        // A proxy or another server answered instead of the platform.
        throw failure('contract', 'unexpected_response', 'The answer did not come from the platform API.', status);
      }
    } catch (error) {
      if (error instanceof ApiFailure) throw error;
      if (options.signal?.aborted) throw error;
      if (deadline.aborted) throw failure('timeout', 'timeout', 'The platform did not answer in time.');
      throw failure('network', 'unreachable', 'The platform could not be reached.');
    }

    if (status < 200 || status > 299) {
      const envelope = errorEnvelope.safeParse(body);
      if (status === 401) onUnauthorized();
      if (!envelope.success) {
        throw failure('contract', 'unexpected_response', 'The answer did not come from the platform API.', status);
      }
      const { code, message, correlation_id } = envelope.data.error;
      throw new ApiFailure('api', message, { status, code, correlationId: correlation_id, traceId });
    }
    const parsed = schema.safeParse(body);
    if (!parsed.success) {
      throw failure('contract', 'contract_mismatch', 'The answer does not match the API contract of this portal.', status);
    }
    return { data: parsed.data, replayed, correlationId, traceId };
  }

  return {
    request,
    get: async (path, schema, signal) => (await request(path, schema, { signal })).data,
  };
}
