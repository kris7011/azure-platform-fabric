import { screen, within } from '@testing-library/react';
import { describe, expect, it } from 'vitest';
import { correlation, entra, execution, fakeApi, json, recorded } from '../test/fake-api';
import { open } from '../test/render';
import { policyBundle, roleDefinitions, workloadRoles } from './platform/repository';

const digest = 'a'.repeat(64);
const workload = {
  'GET /v1/workloads/ledger': () => json(200, { name: 'ledger', owner: 'ledger-team' }),
  'GET /v1/workloads/ledger/manifest': () => json(200, recorded(1)),
  'GET /v1/workloads/ledger/execution': () => json(200, execution('succeeded', 1, 1)),
};
const plan = {
  id: digest, created_at_ms: 1_700_000_000_000, plan_digest: digest, parameters_json: '{"parameters":{}}',
  content: {
    contract: 'platform.fabric/azure-plan/v2', workload: 'ledger', owner: 'ledger-team', workload_environment: 'development',
    environment: 'development', stream_version: 1, receipt_job_id: correlation, subscription_id: correlation,
    deployment_scope: '/subscriptions/x/resourceGroups/y', region: 'westeurope',
    network: { address: '10.10.0.0/16', workloads: '10.10.1.0/24', private_endpoints: '10.10.2.0/24' },
    template_digest: digest, parameter_digest: digest, cost_allocation: 'ledger-team--ledger',
  },
};
const evaluation = {
  id: correlation, workload: 'ledger', stream_version: 1, plan_id: digest, policy_name: 'fabric-baseline', policy_version: 1,
  policy_digest: digest, evaluator_version: 1, evaluated_at_ms: 1, correlation_id: correlation, provenance: 'offline_evaluation',
  decision: 'blocked',
  findings: [{ rule: 'storage-shared-key-access', rule_version: '1.0.0', effect: 'deny', resource: 'r', resource_type: 'Microsoft.Storage/storageAccounts', outcome: 'non_compliant', explanation: 'shared keys are allowed', exception_id: null }],
};

describe('what the portal claims', () => {
  it('labels plans as planned and never as deployed', async () => {
    const api = fakeApi({
      ...workload,
      'GET /v1/session': () => json(200, entra(['reader', 'planner', 'policy_evaluator'])),
      'GET /v1/workloads/ledger/azure-plans': () => json(200, { items: [plan], next_after: null }),
      [`POST /v1/workloads/ledger/azure-plans/${digest}/policy-evaluations`]: () => json(201, evaluation),
    });
    const user = open('/workloads/ledger/plans');
    const card = await screen.findByRole('article', { name: 'Plan for version 1' });
    expect(within(card).getByText('Planned')).toBeVisible();
    expect(within(card).getByText('Not deployed')).toBeVisible();
    await user.click(within(card).getByRole('button', { name: 'Evaluate against policy…' }));
    expect(api.received.some(({ method }) => method === 'POST')).toBe(false);
    await user.click(within(screen.getByRole('dialog')).getByRole('button', { name: 'Evaluate' }));
    expect(await screen.findByText(/Offline evaluation recorded: blocked/)).toBeVisible();
  });

  it('labels evaluations as offline and shows why the gate blocks', async () => {
    fakeApi({
      ...workload,
      'GET /v1/session': () => json(200, entra(['reader', 'governance_reader'])),
      'GET /v1/workloads/ledger/policy-evaluations': () => json(200, { items: [{ sequence: 1, evaluation }], next_after: null }),
      'GET /v1/workloads/ledger/policy-exceptions': () => json(200, { items: [], next_after: null }),
    });
    open('/workloads/ledger/governance');
    expect(await screen.findByText('Offline evaluation')).toBeVisible();
    expect(screen.getByText('Blocked')).toBeVisible();
    expect(screen.getByText('shared keys are allowed')).toBeVisible();
    expect(screen.getByText(/no statement about resources in Azure/)).toBeVisible();
  });

  it('marks an evaluation of an earlier version, so an old decision is not read as current', async () => {
    const allowed = { ...evaluation, decision: 'allowed', findings: [] };
    const current = { ...allowed, id: correlation.replace('ba', 'bb'), stream_version: 2 };
    fakeApi({
      ...workload,
      'GET /v1/workloads/ledger/execution': () => json(200, execution('succeeded', 2, 2)),
      'GET /v1/session': () => json(200, entra(['reader', 'governance_reader'])),
      'GET /v1/workloads/ledger/policy-evaluations': () =>
        json(200, { items: [{ sequence: 1, evaluation: allowed }, { sequence: 2, evaluation: current }], next_after: null }),
      'GET /v1/workloads/ledger/policy-exceptions': () => json(200, { items: [], next_after: null }),
    });
    open('/workloads/ledger/governance');
    const old = await screen.findByRole('article', { name: 'Evaluation of version 1' });
    expect(await within(old).findByText('Superseded by a newer version')).toBeVisible();
    const latest = screen.getByRole('article', { name: 'Evaluation of version 2' });
    expect(within(latest).queryByText('Superseded by a newer version')).toBeNull();
    expect(screen.getByText(/checks age, policy and exceptions again/)).toBeVisible();
  });

  it('does not claim that no allocation ran when a scope has no rows', async () => {
    fakeApi({
      'GET /v1/session': () => json(200, entra(['cost_reader'])),
      'GET /v1/teams/ledger-team/costs': () => json(200, { items: [], next_after: null }),
      'GET /v1/teams/ledger-team/budgets': () => json(200, { items: [], next_after: null }),
    });
    open('/costs');
    expect(await screen.findByText(/No allocated cost is recorded for this scope and month/)).toBeVisible();
    expect(screen.queryByText(/No allocation run covers this month/)).toBeNull();
  });

  it('labels costs as synthetic and missing months as unknown', async () => {
    fakeApi({
      'GET /v1/session': () => json(200, entra(['cost_reader'])),
      'GET /v1/teams/ledger-team/costs': () => json(200, { items: [], next_after: null }),
      'GET /v1/teams/ledger-team/budgets': () => json(200, { items: [], next_after: null }),
    });
    open('/costs');
    expect(await screen.findByText(/no Azure billing data/)).toBeVisible();
    expect(await screen.findByText(/unknown and not zero/)).toBeVisible();
  });

  it('refuses a control report or a deployment state that it does not know', async () => {
    fakeApi({
      'GET /v1/session': () => json(200, { ...entra(['planner']), capabilities: { ...entra([]).capabilities, cloud_execution: true } }),
    });
    open('/platform');
    expect(await screen.findByText('Unexpected answer')).toBeVisible();
  });

  it('shows the statement of the control mapping', async () => {
    fakeApi({
      'GET /v1/session': () => json(200, entra(['auditor'], [])),
      'GET /v1/audit/controls': () => json(200, {
        framework: 'ISO/IEC 27001:2022', statement: 'This is no conformity statement.', mapping_version: 2, through_sequence: 4,
        controls: [{ reference: 'A.5.1', objective: 'o', implementation_status: 'partial', evidence_availability: 'partial', known_gaps: ['gap one'], observed_evidence: [{ kind: 'policy_evaluation', source_class: 'offline_evaluation', records: 3 }] }],
      }),
      'GET /v1/audit/evidence': () => json(200, { items: [], next_after: null }),
    });
    open('/audit');
    expect(await screen.findByText('This is no conformity statement.')).toBeVisible();
    expect(screen.getByText('gap one')).toBeVisible();
  });

  it('reads roles and rules from the reviewed files', () => {
    expect(workloadRoles.map((role) => role.name)).toEqual(['Fabric workload deployer', 'Fabric private link attachment']);
    expect(workloadRoles.every((role) => role.actions.every((action) => action.startsWith('Microsoft.')))).toBe(true);
    expect(policyBundle.rules).toHaveLength(11);
    expect(roleDefinitions('resource broken {')).toEqual([]);
  });

  it('links to Grafana only at the configured address and builds trace links from valid IDs', async () => {
    fakeApi({ 'GET /v1/session': () => json(200, entra(['reader'])) });
    const user = open('/observability');
    const link = await screen.findByRole('link', { name: 'Durable execution' });
    expect(link).toHaveAttribute('href', 'http://127.0.0.1:3000/d/fabric-execution');
    const field = screen.getByLabelText('Trace ID');
    await user.type(field, '"}] javascript:');
    expect(screen.queryByRole('link', { name: 'Open trace' })).toBeNull();
    await user.clear(field);
    await user.type(field, 'ab'.repeat(16));
    expect(screen.getByRole('link', { name: 'Open trace' }).getAttribute('href')).toMatch(/^http:\/\/127\.0\.0\.1:3000\/explore\?/);
  });
});

describe('operations', () => {
  const job = {
    job_id: correlation, source_event_id: correlation, stream_id: 'ledger', stream_version: 2, command_id: correlation,
    correlation_id: correlation, handler: 'reconcile_workload', state: 'dead_lettered', attempt_count: 4, attempt_limit: 4,
    eligible_at_ms: 1, created_at_ms: 1, updated_at_ms: 1, completed_at_ms: 2, error_class: 'lease_expired', lease: null, result: null,
  };

  it('shows dead letters and offers no administrative action', async () => {
    fakeApi({ 'GET /v1/jobs/dead-letter': () => json(200, { jobs: [job], next_after_id: null }) });
    open('/operations');
    expect(await screen.findByText('Dead letter')).toBeVisible();
    expect(screen.getByText('lease_expired')).toBeVisible();
    expect(screen.queryByRole('button', { name: /requeue|reconcile|retry/i })).toBeNull();
  });

  it('shows every attempt of a job', async () => {
    const attempt = (generation: number, outcome: string, error_class: string | null) => ({
      generation, worker_id: correlation, outcome, error_class, started_at_ms: 1, ended_at_ms: 2,
    });
    fakeApi({
      [`GET /v1/jobs/${correlation}`]: () => json(200, job),
      [`GET /v1/jobs/${correlation}/attempts`]: () => json(200, {
        attempts: [attempt(1, 'retry_scheduled', 'lease_expired'), attempt(2, 'dead_lettered', 'transient_storage')],
        next_after_generation: null,
      }),
    });
    open(`/jobs/${correlation}`);
    expect(await screen.findByText('retry scheduled')).toBeVisible();
    expect(screen.getByText('transient_storage')).toBeVisible();
    expect(screen.getByText('4 of 4')).toBeVisible();
  });
});
