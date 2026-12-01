import { describe, expect, it, vi } from 'vitest';
import { z } from 'zod';
import { fakeApi, json, refusal } from '../test/fake-api';
import { ApiFailure, createClient, newId } from './client';
import { createApi } from './endpoints';

const schema = z.object({ value: z.number() });
const unauthorized = vi.fn();
const client = (token?: string, timeoutMs = 1_000) => createClient({ token: () => token, onUnauthorized: unauthorized, timeoutMs });

async function failed(work: Promise<unknown>): Promise<ApiFailure> {
  try {
    await work;
  } catch (error) {
    if (error instanceof ApiFailure) return error;
    throw error;
  }
  throw new Error('the request succeeded');
}

describe('the API client', () => {
  it('sends identifiers and the token, and never cookies or redirects', async () => {
    const api = fakeApi({ 'GET /x': () => json(200, { value: 1 }) });
    const reply = await client('secret-token').request('/x', schema);
    expect(reply.data).toEqual({ value: 1 });
    const headers = api.received[0]?.headers;
    expect(headers?.get('x-correlation-id')).toBe(reply.correlationId);
    expect(headers?.get('traceparent')).toBe(`00-${reply.traceId}-${headers?.get('traceparent')?.slice(36, 52) ?? ''}-01`);
    expect(headers?.get('authorization')).toBe('Bearer secret-token');
    expect(vi.mocked(fetch).mock.calls[0]?.[1]).toMatchObject({ credentials: 'omit', redirect: 'error', cache: 'no-store' });
  });

  it('reports a refusal with the code and correlation ID of the platform', async () => {
    fakeApi({ 'GET /x': () => refusal(409, 'stale_stream_version') });
    const failure = await failed(client().request('/x', schema));
    expect(failure).toMatchObject({ kind: 'api', status: 409, code: 'stale_stream_version', outcomeUnknown: false });
    expect(failure.correlationId).toBe('ba12e504-803e-467f-841a-80f8aeff0c18');
  });

  it.each([
    ['network', () => new TypeError('Failed to fetch'), true],
    ['contract', () => new Response('<html>Bad gateway</html>', { status: 502 }), true],
    ['contract', () => json(200, { value: 'text' }), true],
    ['contract', () => json(400, { unexpected: true }), true],
    ['api', () => refusal(500, 'internal_error'), true],
    ['api', () => refusal(422, 'invalid_name'), false],
  ] as const)('classifies a %s failure', async (kind, answer, unknown) => {
    fakeApi({ 'GET /x': answer });
    const failure = await failed(client().request('/x', schema));
    expect([failure.kind, failure.outcomeUnknown]).toEqual([kind, unknown]);
  });

  it('gives up at the deadline', async () => {
    fakeApi({});
    vi.mocked(fetch).mockImplementation((_, init) => new Promise((_, reject) => {
      init?.signal?.addEventListener('abort', () => reject(new DOMException('aborted', 'AbortError')));
    }));
    const failure = await failed(client(undefined, 30).request('/x', schema));
    expect([failure.kind, failure.outcomeUnknown]).toEqual(['timeout', true]);
  });

  it('asks for a new identity after 401 only', async () => {
    fakeApi({ 'GET /a': () => refusal(403, 'forbidden'), 'GET /b': () => refusal(401, 'authentication_required') });
    await failed(client('t').request('/a', schema));
    expect(unauthorized).not.toHaveBeenCalled();
    await failed(client('t').request('/b', schema));
    expect(unauthorized).toHaveBeenCalledOnce();
  });

  it('creates version 4 UUIDs', () => {
    const ids = new Set(Array.from({ length: 200 }, newId));
    expect(ids.size).toBe(200);
    for (const id of ids) expect(id).toMatch(/^[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/);
  });

  it('encodes every part of a path that came from an address bar', async () => {
    const api = fakeApi({});
    await failed(createApi(client()).workload('../jobs?x=1#y'));
    expect(api.received[0]?.path).toBe('/v1/workloads/..%2Fjobs%3Fx%3D1%23y');
  });
});
