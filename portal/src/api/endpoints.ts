// One function for each API operation that the portal uses. Screens never build paths themselves.
import * as c from './contracts';
import type { ApiClient, Reply } from './client';

const part = encodeURIComponent;

function query(values: Record<string, string | number | null | undefined>): string {
  const search = new URLSearchParams();
  for (const [name, value] of Object.entries(values)) {
    if (value !== null && value !== undefined && value !== '') search.set(name, String(value));
  }
  const text = search.toString();
  return text ? `?${text}` : '';
}

export interface CatalogFilter {
  after?: string | null;
  owner?: string;
  environment?: string;
}

export type CostScope = { kind: 'workload' | 'team'; name: string } | { kind: 'audit' };

const costPath = (scope: CostScope): string =>
  scope.kind === 'audit' ? '/v1/audit' : `/v1/${scope.kind}s/${part(scope.name)}`;

export type AssistanceTask =
  | { task: 'review_manifest'; manifest: string }
  | { task: 'explain_plan'; workload: string; plan_id: string }
  | { task: 'explain_findings'; workload: string; evaluation_id: string }
  | { task: 'explain_execution'; workload: string };

export interface Command {
  id: string;
  yaml: string;
}

export function createApi({ get, request }: ApiClient) {
  const postJson = <T>(path: string, schema: Parameters<typeof request<T>>[1], body: unknown, signal?: AbortSignal) =>
    request(path, schema, { method: 'POST', contentType: 'application/json', body: JSON.stringify(body), signal });
  const workload = (name: string) => `/v1/workloads/${part(name)}`;

  return {
    session: (signal?: AbortSignal) => get('/v1/session', c.session, signal),
    ready: (signal?: AbortSignal) => get('/health/ready', c.health, signal),

    catalog: (filter: CatalogFilter, signal?: AbortSignal) =>
      get(`/v1/workload-catalog${query({ ...filter, limit: 20 })}`, c.catalog, signal),
    workload: (name: string, signal?: AbortSignal) => get(workload(name), c.workload, signal),
    register: (name: string, owner: string) => postJson('/v1/workloads', c.workload, { name, owner }),

    manifest: (name: string, signal?: AbortSignal) => get(`${workload(name)}/manifest`, c.recordedManifest, signal),
    validate: (yaml: string, signal?: AbortSignal) =>
      request('/v1/workload-manifests/validation', c.validation, {
        method: 'POST', contentType: 'application/yaml', body: yaml, signal,
      }),
    submit: ({ id, yaml }: Command): Promise<Reply<c.RecordedManifest>> =>
      request('/v1/workload-manifests', c.recordedManifest, {
        method: 'POST', contentType: 'application/yaml', body: yaml, headers: { 'X-Command-Id': id },
      }),
    update: (name: string, expectedVersion: number, { id, yaml }: Command): Promise<Reply<c.RecordedManifest>> =>
      request(`${workload(name)}/manifest`, c.recordedManifest, {
        method: 'PUT', contentType: 'application/yaml', body: yaml,
        headers: { 'X-Command-Id': id, 'X-Expected-Stream-Version': String(expectedVersion) },
      }),
    history: (name: string, after: number | null, signal?: AbortSignal) =>
      get(`${workload(name)}/events${query({ after_version: after, limit: 20 })}`, c.history, signal),

    execution: (name: string, signal?: AbortSignal) => get(`${workload(name)}/execution`, c.execution, signal),
    jobs: (name: string, after: number | null, signal?: AbortSignal) =>
      get(`${workload(name)}/jobs${query({ after_version: after, limit: 20 })}`, c.jobs, signal),
    job: (id: string, signal?: AbortSignal) => get(`/v1/jobs/${part(id)}`, c.job, signal),
    attempts: (id: string, after: number | null, signal?: AbortSignal) =>
      get(`/v1/jobs/${part(id)}/attempts${query({ after_generation: after, limit: 20 })}`, c.attempts, signal),
    deadLetters: (after: string | null, signal?: AbortSignal) =>
      get(`/v1/jobs/dead-letter${query({ after_id: after, limit: 20 })}`, c.deadLetters, signal),

    landingZones: (signal?: AbortSignal) => get('/v1/landing-zones', c.landingZones, signal),
    plans: (name: string, after: number | null, signal?: AbortSignal) =>
      get(`${workload(name)}/azure-plans${query({ after, limit: 20 })}`, c.plans, signal),
    createPlan: (name: string, streamVersion: number) =>
      postJson(`${workload(name)}/azure-plans`, c.plan, { stream_version: streamVersion }),
    evaluatePlan: (name: string, planId: string) =>
      postJson(`${workload(name)}/azure-plans/${part(planId)}/policy-evaluations`, c.evaluation, {}),
    evaluations: (name: string, after: number | null, signal?: AbortSignal) =>
      get(`${workload(name)}/policy-evaluations${query({ after, limit: 20 })}`, c.evaluations, signal),
    exceptions: (name: string, after: number | null, signal?: AbortSignal) =>
      get(`${workload(name)}/policy-exceptions${query({ after, limit: 20 })}`, c.policyExceptions, signal),

    evidence: (name: string | null, after: number | null, signal?: AbortSignal) =>
      get(`${name === null ? '/v1/audit' : workload(name)}/evidence${query({ after, limit: 20 })}`, c.evidence, signal),
    controls: (signal?: AbortSignal) => get('/v1/audit/controls', c.controls, signal),
    costs: (scope: CostScope, period: string, after: number | null, signal?: AbortSignal) =>
      get(`${costPath(scope)}/costs${query({ billing_period: period, after, limit: 20 })}`, c.costs, signal),
    budgets: (scope: CostScope, after: number | null, signal?: AbortSignal) =>
      get(`${costPath(scope)}/budgets${query({ after, limit: 20 })}`, c.budgets, signal),

    assist: async (task: AssistanceTask, signal?: AbortSignal) =>
      (await postJson('/v1/assistance', c.assistance, task, signal)).data,
  };
}

export type Api = ReturnType<typeof createApi>;
