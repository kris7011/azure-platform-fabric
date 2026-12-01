import { screen, waitFor, within } from '@testing-library/react';
import { beforeEach, describe, expect, it, vi } from 'vitest';
import { correlation, entra, execution, fakeApi, json, local, recorded, refusal } from '../test/fake-api';
import { open } from '../test/render';

const entry = (name: string, changes: object = {}) => ({
  name, owner: 'ledger-team', environment: 'development', stream_version: 1, execution_state: 'succeeded', desired_version: 1, ...changes,
});
const page = (items: object[], next: string | null = null) => json(200, { items, next_after: next });

beforeEach(() => {
  localStorage.clear();
  sessionStorage.clear();
});

describe('connecting', () => {
  it('explains an unavailable platform and recovers', async () => {
    let up = false;
    fakeApi({
      'GET /v1/session': () => (up ? json(200, local) : new TypeError('Failed to fetch')),
      'GET /v1/workload-catalog': () => page([]),
    });
    const user = open('/');
    expect(await screen.findByText('Platform unavailable', {}, { timeout: 5_000 })).toBeVisible();
    up = true;
    await user.click(screen.getByRole('button', { name: 'Try again' }));
    expect(await screen.findByText('No workload is registered yet.')).toBeVisible();
    expect(screen.getByText('Trusted local, no sign-in')).toBeVisible();
  });

  it('keeps the token in memory and forgets it', async () => {
    const api = fakeApi({
      'GET /v1/session': ({ headers }) =>
        headers.get('authorization') === 'Bearer good' ? json(200, entra(['reader'])) : refusal(401, 'authentication_required'),
      'GET /v1/workload-catalog': () => page([entry('ledger')]),
    });
    const user = open('/');
    await user.type(await screen.findByLabelText('Access token'), 'bad');
    await user.click(screen.getByRole('button', { name: 'Continue' }));
    expect(await screen.findByText(/rejected the token/)).toBeVisible();
    await user.type(screen.getByLabelText('Access token'), 'good');
    await user.click(screen.getByRole('button', { name: 'Continue' }));
    expect(await screen.findByRole('link', { name: 'ledger' })).toBeVisible();
    expect(localStorage.length + sessionStorage.length).toBe(0);
    expect(document.cookie).toBe('');
    expect(document.body.innerHTML).not.toContain('good');

    await user.click(screen.getByRole('button', { name: 'Forget token' }));
    expect(await screen.findByLabelText('Access token')).toHaveValue('');
    expect(screen.queryByRole('link', { name: 'ledger' })).toBeNull();
    expect(api.received.at(-1)?.headers.has('authorization')).toBe(false);
  });

  it('asks again when a token expires during work', async () => {
    let expired = false;
    fakeApi({
      'GET /v1/session': ({ headers }) => (headers.has('authorization') && !expired ? json(200, entra(['reader'])) : refusal(401, 'authentication_required')),
      'GET /v1/workload-catalog': () => (expired ? refusal(401, 'authentication_required') : page([entry('ledger')])),
    });
    const user = open('/');
    await user.type(await screen.findByLabelText('Access token'), 'token');
    await user.click(screen.getByRole('button', { name: 'Continue' }));
    await screen.findByRole('link', { name: 'ledger' });
    expired = true;
    await user.selectOptions(screen.getByLabelText('Environment'), 'staging');
    expect(await screen.findByText(/rejected the token/)).toBeVisible();
  });

  it('shows only what the identity can use', async () => {
    fakeApi({
      'GET /v1/session': () => json(200, entra(['auditor'], [])),
      'GET /v1/audit/controls': () => refusal(403, 'forbidden'),
      'GET /v1/audit/evidence': () => json(200, { items: [], next_after: null }),
    });
    open('/audit');
    const navigation = await screen.findByRole('navigation', { name: 'Main' });
    const links = within(navigation).getAllByRole('link').map((link) => link.textContent);
    expect(links).toEqual(['Platform', 'Costs', 'Audit', 'Observability']);
    // A refusal of the API is shown even where the navigation offered the page.
    expect(await screen.findByText('Not permitted')).toBeVisible();
  });

  it('reports readiness separately from its own pages', async () => {
    fakeApi({ 'GET /health/ready': () => refusal(503, 'not_ready'), 'GET /v1/workload-catalog': () => refusal(500, 'internal_error') });
    open('/');
    expect(await screen.findByText('Platform unavailable')).toBeVisible();
    expect(await screen.findByText(/The database may be unavailable/)).toBeVisible();
  });
});

describe('the catalog', () => {
  it('pages with cursors and filters', async () => {
    const api = fakeApi({
      'GET /v1/workload-catalog?limit=20': () => page([entry('alpha')], 'alpha'),
      'GET /v1/workload-catalog?after=alpha&limit=20': () => page([entry('beta', { environment: null, execution_state: 'no_execution', desired_version: null })]),
      'GET /v1/workload-catalog?owner=team-a&limit=20': () => page([]),
    });
    const user = open('/');
    await screen.findByRole('link', { name: 'alpha' });
    await user.click(screen.getByRole('button', { name: 'Next' }));
    expect(await screen.findByRole('row', { name: 'beta ledger-team No manifest 1 – No execution' })).toBeVisible();
    expect(screen.getByText('Page 2')).toBeVisible();
    await user.click(screen.getByRole('button', { name: 'Previous' }));
    await screen.findByRole('link', { name: 'alpha' });
    await user.type(screen.getByLabelText('Owner'), 'team-a');
    await user.click(screen.getByRole('button', { name: 'Apply' }));
    expect(await screen.findByText('No workload matches this filter.')).toBeVisible();
    expect(api.received.every(({ method }) => method === 'GET')).toBe(true);
  });

  it('does not skip or repeat a page when Next is pressed while a page loads', async () => {
    let answer: (response: Response) => void = () => undefined;
    const api = fakeApi({
      'GET /v1/workload-catalog?limit=20': () => page([entry('alpha')], 'alpha'),
      'GET /v1/workload-catalog?after=alpha&limit=20': () => new Promise<Response>((resolve) => { answer = resolve; }),
    });
    const user = open('/');
    await screen.findByRole('link', { name: 'alpha' });
    await user.click(screen.getByRole('button', { name: 'Next' }));
    await user.click(screen.getByRole('button', { name: 'Next' }));
    answer(page([entry('beta')], 'beta'));
    expect(await screen.findByRole('link', { name: 'beta' })).toBeVisible();
    expect(screen.getByText('Page 2')).toBeVisible();
    await user.click(screen.getByRole('button', { name: 'Previous' }));
    expect(await screen.findByRole('link', { name: 'alpha' })).toBeVisible();
    expect(screen.getByText('Page 1')).toBeVisible();
    expect(api.sent('GET', '/v1/workload-catalog?after=alpha&limit=20')).toHaveLength(1);
  });

  it('registers a name and reports a duplicate', async () => {
    let calls = 0;
    const api = fakeApi({
      'POST /v1/workloads': () => {
        calls += 1;
        return calls === 1 ? refusal(409, 'workload_exists', 'A workload with this name already exists.') : json(201, { name: 'ledger', owner: 'team-a' });
      },
      'GET /v1/workloads/ledger': () => json(200, { name: 'ledger', owner: 'team-a' }),
      'GET /v1/workloads/ledger/manifest': () => refusal(404, 'manifest_not_found'),
      'GET /v1/workloads/ledger/execution': () => json(200, { ...execution('no_execution'), job_id: null }),
    });
    const user = open('/register');
    await user.type(await screen.findByLabelText('Name'), 'ledger');
    await user.type(screen.getByLabelText('Owner'), 'team-a');
    await user.click(screen.getByRole('button', { name: 'Register' }));
    expect(await screen.findByText('A workload with this name already exists.')).toBeVisible();
    await user.click(screen.getByRole('button', { name: 'Register' }));
    expect(await screen.findByRole('heading', { name: 'ledger' })).toBeVisible();
    expect(await screen.findByText(/No manifest yet/)).toBeVisible();
    expect(JSON.parse(api.sent('POST', '/v1/workloads')[0]?.body ?? '')).toEqual({ name: 'ledger', owner: 'team-a' });
  });
});

describe('a workload', () => {
  const base = {
    'GET /v1/workloads/ledger': () => json(200, { name: 'ledger', owner: 'ledger-team' }),
    'GET /v1/workloads/ledger/manifest': () => json(200, recorded(2)),
  };

  it('distinguishes intent, local desired state and Azure', async () => {
    fakeApi({ ...base, 'GET /v1/workloads/ledger/execution': () => json(200, execution('pending', 2, 1)) });
    open('/workloads/ledger');
    expect(await screen.findByText('Behind intent version 2')).toBeVisible();
    expect(screen.getByText('Not deployed')).toBeVisible();
  });

  it('follows an execution until it settles', async () => {
    const states = [execution('accepted'), execution('running'), execution('succeeded', 1, 1)];
    let reads = 0;
    fakeApi({
      ...base,
      'GET /v1/workloads/ledger/execution': () => json(200, states[Math.min(reads++, states.length - 1)]),
      'GET /v1/workloads/ledger/jobs': () => json(200, { jobs: [], next_after_version: null }),
    });
    open('/workloads/ledger/execution');
    expect(await screen.findByText('Accepted')).toBeVisible();
    expect(await screen.findByText('Running', {}, { timeout: 5_000 })).toBeVisible();
    expect(await screen.findByText('Succeeded', {}, { timeout: 5_000 })).toBeVisible();
  });

  it('keeps governed sections away from trusted-local callers', async () => {
    fakeApi({ ...base, 'GET /v1/workloads/ledger/execution': () => json(200, execution('succeeded', 2, 2)) });
    open('/workloads/ledger/governance');
    expect(await screen.findByText(/not available to you/)).toBeVisible();
    const tabs = within(screen.getByRole('navigation', { name: 'Workload' })).getAllByRole('link');
    expect(tabs.map((tab) => tab.textContent)).toEqual(['Overview', 'Manifest', 'History', 'Execution']);
  });

  it('reports an unknown workload', async () => {
    fakeApi({ 'GET /v1/workloads/nothing': () => refusal(404, 'workload_not_found', 'Workload was not found.') });
    open('/workloads/nothing');
    expect(await screen.findByText('Workload was not found.')).toBeVisible();
  });

  it('keeps shown data when a later read of it fails', async () => {
    let fail = false;
    fakeApi({
      ...base,
      'GET /v1/workloads/ledger/execution': () => (fail ? refusal(500, 'internal_error') : json(200, execution('running', 2, 1))),
      'GET /v1/workloads/ledger/jobs': () => json(200, { jobs: [], next_after_version: null }),
    });
    open('/workloads/ledger/execution');
    expect(await screen.findByText('Running')).toBeVisible();
    fail = true;
    expect(await screen.findByRole('alert', {}, { timeout: 5_000 })).toHaveTextContent('Platform error');
    expect(screen.getByText('Running')).toBeVisible();
  });

  it('shows no rows of an earlier filter when the new one fails', async () => {
    let fail = false;
    fakeApi({ 'GET /v1/workload-catalog': () => (fail ? refusal(500, 'internal_error') : page([entry('ledger')])) });
    const user = open('/');
    await screen.findByRole('link', { name: 'ledger' });
    fail = true;
    await user.selectOptions(screen.getByLabelText('Environment'), 'staging');
    await waitFor(() => expect(screen.getByRole('alert')).toBeVisible());
    expect(screen.queryByRole('link', { name: 'ledger' })).toBeNull();
  });
});

describe('a page', () => {
  it('that fails leaves the rest of the portal usable', async () => {
    vi.spyOn(console, 'error').mockImplementation(() => undefined);
    // The contract accepts this integer, and no calendar has that date.
    const event = {
      event_id: correlation, stream_version: 1, event_type: 'WorkloadRegistered', event_schema_version: 1,
      timestamp_unix_ms: 9_000_000_000_000_000, command_id: correlation, correlation_id: correlation, payload: { owner: 'ledger-team' },
    };
    fakeApi({
      'GET /v1/workload-catalog': () => page([entry('ledger')]),
      'GET /v1/workloads/ledger': () => json(200, { name: 'ledger', owner: 'ledger-team' }),
      'GET /v1/workloads/ledger/events': () => json(200, { events: [event], next_after_version: null }),
    });
    const user = open('/workloads/ledger/history');
    expect(await screen.findByRole('alert')).toHaveTextContent('Portal error');
    await user.click(within(screen.getByRole('navigation', { name: 'Main' })).getByRole('link', { name: 'Workloads' }));
    expect(await screen.findByRole('link', { name: 'ledger' })).toBeVisible();
    expect(screen.queryByRole('alert')).toBeNull();
  });

  it('names itself in the document title', async () => {
    fakeApi({
      'GET /v1/workload-catalog': () => page([]),
      'GET /v1/jobs/dead-letter': () => json(200, { jobs: [], next_after_id: null }),
    });
    const user = open('/');
    await screen.findByRole('heading', { name: 'Workloads' });
    expect(document.title).toBe('Workloads – Fabric developer portal');
    await user.click(screen.getByRole('link', { name: 'Operations' }));
    await screen.findByRole('heading', { name: 'Operations' });
    expect(document.title).toBe('Operations – Fabric developer portal');
  });
});
