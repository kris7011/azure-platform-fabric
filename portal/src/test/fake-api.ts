import { vi } from 'vitest';

export interface Received {
  method: string;
  path: string;
  headers: Headers;
  body: string;
}

export type Answer = Response | Error | Promise<Response>;
type Handler = (request: Received) => Answer;

export const json = (status: number, body: unknown, headers: Record<string, string> = {}): Response =>
  new Response(JSON.stringify(body), { status, headers: { 'Content-Type': 'application/json', ...headers } });

export const correlation = 'ba12e504-803e-467f-841a-80f8aeff0c18';

export const refusal = (status: number, code: string, message = `Refused with ${code}.`): Response =>
  json(status, { error: { code, message, correlation_id: correlation } });

export const local = {
  auth_mode: 'trusted_local', principal: null, permissions: ['reader', 'contributor', 'operator'], teams: null,
  capabilities: { azure_planning: false, governance: false, assistance: 'deterministic_rules', cloud_execution: false },
  links: { grafana: null },
};

export const entra = (permissions: string[], teams = ['ledger-team']) => ({
  auth_mode: 'entra', principal: { object_id: '31000000-0000-4000-8000-000000000001', delegated: true }, permissions, teams,
  capabilities: { azure_planning: true, governance: true, assistance: 'deterministic_rules', cloud_execution: false },
  links: { grafana: 'http://127.0.0.1:3000' },
});

export const recorded = (version: number, owner = 'ledger-team', environment = 'development') => ({
  stream_version: version,
  manifest: {
    apiVersion: 'platform.fabric/v1', kind: 'Workload', metadata: { name: 'ledger', owner }, spec: { environment },
  },
});

export const execution = (state: string, intent = 1, desired: number | null = null) => ({
  stream_id: 'ledger', intent_version: intent, state, message_id: correlation, job_id: correlation,
  desired_state: desired === null ? null : { stream_version: desired, job_id: correlation, owner: 'ledger-team', environment: 'development' },
});

/** Replaces the network. A request without a handler fails the test that made it. */
export function fakeApi(routes: Record<string, Handler>) {
  const received: Received[] = [];
  const all: Record<string, Handler> = {
    'GET /v1/session': () => json(200, local),
    'GET /health/ready': () => json(200, { status: 'ready' }),
    ...routes,
  };
  vi.spyOn(globalThis, 'fetch').mockImplementation(async (input, init) => {
    const path = input as string;
    const method = init?.method ?? 'GET';
    const request = { method, path, headers: new Headers(init?.headers), body: (init?.body as string | undefined) ?? '' };
    received.push(request);
    const handler = all[`${method} ${path}`] ?? all[`${method} ${path.split('?')[0] ?? ''}`];
    if (!handler) throw new Error(`no handler for ${method} ${path}`);
    const answer = await handler(request);
    if (answer instanceof Error) throw answer;
    return answer;
  });
  return { received, sent: (method: string, path: string) => received.filter((r) => r.method === method && r.path === path) };
}
