// The API contract as this portal uses it. Responses are checked at runtime, so a mismatch becomes a
// visible error instead of a wrong screen. Objects ignore fields that the portal does not read.
import { z } from 'zod';

// Zod would otherwise probe for `eval`, which the content security policy reports as a violation.
z.config({ jitless: true });

const uuid = z.string().regex(/^[0-9a-f]{8}(-[0-9a-f]{4}){3}-[0-9a-f]{12}$/i);
const slug = z.string().max(63);
const ms = z.number().int();

export const environments = ['development', 'staging', 'production'] as const;
export const environment = z.enum(environments);
export type Environment = z.infer<typeof environment>;

export const permissions = [
  'reader', 'contributor', 'planner', 'approver', 'operator', 'policy_evaluator', 'governance_reader',
  'exception_requester', 'exception_approver', 'cost_reader', 'auditor',
] as const;
export type Permission = (typeof permissions)[number];

export const session = z.object({
  auth_mode: z.enum(['trusted_local', 'entra']),
  principal: z.object({ object_id: uuid, delegated: z.boolean() }).nullable(),
  permissions: z.array(z.enum(permissions)),
  teams: z.array(slug).nullable(),
  capabilities: z.object({
    azure_planning: z.boolean(),
    governance: z.boolean(),
    assistance: z.enum(['disabled', 'deterministic_rules', 'model']),
    cloud_execution: z.literal(false),
  }),
  links: z.object({ grafana: z.string().nullable() }),
});
export type Session = z.infer<typeof session>;

export const health = z.object({ status: z.enum(['live', 'ready']) });

export const executionState = z.enum([
  'no_execution', 'accepted', 'pending', 'running', 'retry_scheduled', 'succeeded', 'dead_lettered',
]);
export type ExecutionState = z.infer<typeof executionState>;

export const workload = z.object({ name: slug, owner: slug });
export const catalogEntry = workload.extend({
  environment: environment.nullable(),
  stream_version: z.number().int(),
  execution_state: executionState,
  desired_version: z.number().int().nullable(),
});
export type CatalogEntry = z.infer<typeof catalogEntry>;
export const catalog = z.object({ items: z.array(catalogEntry), next_after: slug.nullable() });

export const manifest = z.object({
  apiVersion: z.string(),
  kind: z.string(),
  metadata: workload,
  spec: z.object({ environment }),
});
export type Manifest = z.infer<typeof manifest>;
export const recordedManifest = z.object({ stream_version: z.number().int(), manifest });
export type RecordedManifest = z.infer<typeof recordedManifest>;
export const validation = z.object({ schema_valid: z.literal(true), recorded: z.literal(false), manifest });

export const workloadEvent = z.object({
  event_id: uuid,
  stream_version: z.number().int(),
  event_type: z.string(),
  event_schema_version: z.number().int(),
  timestamp_unix_ms: ms,
  command_id: uuid,
  correlation_id: uuid,
  payload: z.object({ owner: slug, environment: environment.optional() }),
});
export type WorkloadEvent = z.infer<typeof workloadEvent>;
export const history = z.object({ events: z.array(workloadEvent), next_after_version: z.number().int().nullable() });

export const execution = z.object({
  stream_id: slug,
  intent_version: z.number().int(),
  state: executionState,
  job_id: uuid.nullable(),
  desired_state: z
    .object({ stream_version: z.number().int(), job_id: uuid, owner: slug, environment })
    .nullable(),
});
export type Execution = z.infer<typeof execution>;

export const job = z.object({
  job_id: uuid,
  source_event_id: uuid,
  stream_id: slug,
  stream_version: z.number().int(),
  command_id: uuid,
  correlation_id: uuid,
  handler: z.string(),
  state: executionState,
  attempt_count: z.number().int(),
  attempt_limit: z.number().int(),
  eligible_at_ms: ms,
  created_at_ms: ms,
  updated_at_ms: ms,
  completed_at_ms: ms.nullable(),
  error_class: z.string().nullable(),
  lease: z.object({ worker_id: uuid, generation: z.number().int(), expires_at_ms: ms.nullable() }).nullable(),
  result: z.object({ disposition: z.string(), owner: slug, environment: z.string() }).nullable(),
});
export type Job = z.infer<typeof job>;
export const jobs = z.object({ jobs: z.array(job), next_after_version: z.number().int().nullable() });
export const deadLetters = z.object({ jobs: z.array(job), next_after_id: uuid.nullable() });

export const attempt = z.object({
  generation: z.number().int(),
  worker_id: uuid,
  outcome: z.string(),
  error_class: z.string().nullable(),
  started_at_ms: ms,
  ended_at_ms: ms.nullable(),
});
export const attempts = z.object({ attempts: z.array(attempt), next_after_generation: z.number().int().nullable() });

const digest = z.string().regex(/^[0-9a-f]{64}$/);
const network = z.object({ address: z.string(), workloads: z.string(), private_endpoints: z.string() });

export const landingZones = z.object({
  status: z.literal('configured'),
  deployed: z.literal(false),
  tenant_id: uuid,
  template_digest: digest,
  zones: z.array(
    z.object({
      name: z.string(),
      workload_environment: environment.nullable(),
      subscription_id: uuid,
      region: z.string(),
      network,
    }),
  ),
});

export const plan = z.object({
  id: digest,
  content: z.object({
    contract: z.string(),
    workload: slug,
    owner: slug,
    workload_environment: environment,
    environment: z.string(),
    stream_version: z.number().int(),
    receipt_job_id: uuid,
    subscription_id: uuid,
    deployment_scope: z.string(),
    region: z.string(),
    network,
    template_digest: digest,
    parameter_digest: digest,
    cost_allocation: z.string().optional(),
  }),
  created_at_ms: ms,
  plan_digest: digest,
  parameters_json: z.string(),
});
export type Plan = z.infer<typeof plan>;

const page = <T extends z.ZodType>(item: T) => z.object({ items: z.array(item), next_after: z.number().int().nullable() });
export const plans = page(plan);

export const sourceClass = z.enum(['local_observed', 'offline_evaluation', 'synthetic_fixture', 'provider_observed']);
export type SourceClass = z.infer<typeof sourceClass>;

export const finding = z.object({
  rule: z.string(),
  rule_version: z.string(),
  effect: z.string(),
  resource: z.string(),
  resource_type: z.string(),
  outcome: z.enum(['compliant', 'non_compliant', 'exempt', 'not_applicable', 'indeterminate']),
  explanation: z.string(),
  exception_id: uuid.nullable(),
});
export type Finding = z.infer<typeof finding>;

export const evaluation = z.object({
  id: uuid,
  workload: slug,
  stream_version: z.number().int(),
  plan_id: digest,
  policy_name: z.string(),
  policy_version: z.number().int(),
  policy_digest: digest,
  evaluator_version: z.number().int(),
  evaluated_at_ms: ms,
  correlation_id: uuid,
  provenance: sourceClass,
  decision: z.enum(['allowed', 'blocked']),
  findings: z.array(finding),
});
export type Evaluation = z.infer<typeof evaluation>;
export const evaluations = page(z.object({ sequence: z.number().int(), evaluation }));

export const policyException = z.object({
  exception: z.object({
    id: uuid,
    plan_id: digest,
    rule: z.string(),
    resource: z.string(),
    justification: z.string(),
    expires_at_ms: ms,
  }),
  status: z.enum(['requested', 'active', 'rejected', 'revoked', 'expired']),
  local_exception_only: z.literal(true),
});
export const policyExceptions = page(policyException);

export const evidence = page(
  z.object({
    sequence: z.number().int(),
    evidence: z.object({
      evidence_id: digest,
      kind: z.string(),
      source_id: z.string(),
      source_class: sourceClass,
      workload: slug.nullable(),
      team: slug.nullable(),
      occurred_at_ms: ms,
      correlation_id: uuid.nullable(),
      content_digest: digest,
    }),
  }),
);

export const costs = page(
  z.object({
    run_id: uuid,
    currency: z.string(),
    basis: z.string(),
    workload: slug.nullable(),
    team: slug.nullable(),
    environment: z.string().nullable(),
    kind: z.string(),
    amount: z.string(),
    source_class: sourceClass,
  }),
);

export const budgets = page(
  z.object({
    sequence: z.number().int(),
    evaluation: z.object({
      budget_id: z.string(),
      from: z.string(),
      to: z.string(),
      currency: z.string(),
      basis: z.string(),
      amount: z.string(),
      allocated_cost: z.string(),
      remaining: z.string(),
      reached_threshold: z.number().nullable(),
      state: z.string(),
      missing_periods: z.array(z.string()),
      source_class: sourceClass,
      evaluated_at_ms: ms,
    }),
  }),
);

export const controls = z.object({
  framework: z.string(),
  statement: z.string(),
  mapping_version: z.number().int(),
  through_sequence: z.number().int(),
  controls: z.array(
    z.object({
      reference: z.string(),
      objective: z.string(),
      implementation_status: z.enum(['partial', 'planned']),
      evidence_availability: z.enum(['available', 'partial', 'missing', 'not_collected']),
      known_gaps: z.array(z.string()),
      observed_evidence: z.array(z.object({ kind: z.string(), source_class: sourceClass, records: z.number().int() })),
    }),
  ),
});

export const assistance = z.object({
  origin: z.enum(['deterministic_rules', 'model']),
  degraded: z.enum(['timeout', 'unavailable', 'busy', 'invalid_answer']).nullable(),
  authoritative: z.literal(false),
  advice: z.object({
    summary: z.string().max(2000),
    points: z.array(z.object({ kind: z.enum(['observation', 'risk', 'suggestion', 'next_step']), text: z.string().max(2000) })),
    suggested_manifest: z.object({ name: slug, owner: slug, environment }).nullable(),
  }),
});
export type Assistance = z.infer<typeof assistance>;

export const errorEnvelope = z.object({
  error: z.object({ code: z.string(), message: z.string(), correlation_id: z.string() }),
});
