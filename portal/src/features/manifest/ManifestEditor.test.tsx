import { screen, waitFor, within } from '@testing-library/react';
import { describe, expect, it, vi } from 'vitest';
import { execution, fakeApi, json, recorded, refusal, type Answer } from '../../test/fake-api';
import { open } from '../../test/render';

const validation = '/v1/workload-manifests/validation';
const path = '/v1/workloads/ledger/manifest';

function workload(update: () => Answer, current = () => recorded(3)) {
  return fakeApi({
    'GET /v1/workloads/ledger': () => json(200, { name: 'ledger', owner: 'ledger-team' }),
    [`GET ${path}`]: () => json(200, current()),
    'GET /v1/workloads/ledger/execution': () => json(200, execution('succeeded', 3, 3)),
    [`POST ${validation}`]: ({ body }) =>
      json(200, { schema_valid: true, recorded: false, manifest: recorded(0, 'ledger-team', /environment: (\w+)/.exec(body)?.[1]).manifest }),
    [`PUT ${path}`]: update,
  });
}

async function change(user: ReturnType<typeof open>) {
  const area = await screen.findByLabelText('Manifest (YAML)');
  await user.clear(area);
  await user.paste('apiVersion: platform.fabric/v1\nkind: Workload\nmetadata:\n  name: ledger\n  owner: ledger-team\nspec:\n  environment: staging\n');
  await user.click(screen.getByRole('button', { name: 'Validate with the platform' }));
  return screen.findByRole('region', { name: 'Preview' });
}

async function confirm(user: ReturnType<typeof open>, name = 'Submit…') {
  await user.click(await screen.findByRole('button', { name }));
  await user.click(within(screen.getByRole('dialog')).getByRole('button', { name: 'Submit manifest' }));
}

describe('the manifest editor', () => {
  it('previews what the platform understood and submits only after confirmation', async () => {
    let version = 3;
    const api = workload(
      () => {
        version = 4;
        return json(200, recorded(4, 'ledger-team', 'staging'), { 'Idempotency-Replayed': 'false' });
      },
      () => recorded(version, 'ledger-team', version === 3 ? 'development' : 'staging'),
    );
    const user = open('/workloads/ledger/manifest');
    const preview = await change(user);
    expect(within(preview).getByRole('row', { name: 'Environment development staging' })).toBeVisible();
    expect(api.sent('PUT', path)).toHaveLength(0);

    await user.click(within(preview).getByRole('button', { name: 'Submit…' }));
    await user.click(within(screen.getByRole('dialog')).getByRole('button', { name: 'Cancel' }));
    expect(api.sent('PUT', path)).toHaveLength(0);

    await confirm(user);
    expect(await screen.findByText('Recorded as version 4.')).toBeVisible();
    const [sent] = api.sent('PUT', path);
    expect(sent?.headers.get('x-expected-stream-version')).toBe('3');
    expect(sent?.headers.get('x-command-id')).toMatch(/^[0-9a-f-]{36}$/);
    expect(sent?.headers.get('content-type')).toBe('application/yaml');
    expect(sent?.body).toContain('environment: staging');
    expect(await screen.findByText(/Version 4 is recorded/)).toBeVisible();
  });

  it('never presents its own hints as the verdict of the platform', async () => {
    workload(() => json(200, recorded(4)));
    const user = open('/workloads/ledger/manifest');
    const area = await screen.findByLabelText('Manifest (YAML)');
    expect(screen.getByText(/The platform has not checked this draft/)).toBeVisible();
    await user.clear(area);
    await user.paste('kind: Workload\nextra: 1');
    expect(await screen.findByText('extra is not a field of the manifest.')).toBeVisible();
    // A hint does not block the platform's own check.
    expect(screen.getByRole('button', { name: 'Validate with the platform' })).toBeEnabled();
    expect(screen.queryByRole('region', { name: 'Preview' })).toBeNull();
  });

  it('shows the validation failure of the platform and offers no submission', async () => {
    fakeApi({ [`POST ${validation}`]: () => refusal(422, 'invalid_environment', 'Environment must be development, staging or production.') });
    const user = open('/manifests/new');
    await user.click(await screen.findByRole('button', { name: 'Validate with the platform' }));
    const alert = await screen.findByRole('alert');
    expect(alert).toHaveTextContent('Environment must be development, staging or production.');
    expect(alert).toHaveTextContent('invalid_environment');
    expect(alert).toHaveTextContent('ba12e504-803e-467f-841a-80f8aeff0c18');
    expect(screen.queryByRole('button', { name: 'Submit…' })).toBeNull();
  });

  it('discards the preview when the text changes', async () => {
    workload(() => json(200, recorded(4)));
    const user = open('/workloads/ledger/manifest');
    await change(user);
    await user.type(screen.getByLabelText('Manifest (YAML)'), '#');
    expect(screen.queryByRole('region', { name: 'Preview' })).toBeNull();
  });

  it('ignores a validation answer for text that has changed since', async () => {
    let answer: (response: Response) => void = () => undefined;
    const api = workload(() => json(200, recorded(4)));
    const user = open('/workloads/ledger/manifest');
    const area = await screen.findByLabelText('Manifest (YAML)');
    vi.mocked(fetch).mockImplementationOnce(() => new Promise<Response>((resolve) => { answer = resolve; }));
    await user.click(screen.getByRole('button', { name: 'Validate with the platform' }));
    await user.type(area, '#');
    answer(json(200, { schema_valid: true, recorded: false, manifest: recorded(0, 'ledger-team', 'staging').manifest }));
    // The editor is ready for the new text, and nothing offers to submit the old one.
    expect(await screen.findByRole('button', { name: 'Validate with the platform' })).toBeEnabled();
    await new Promise((resolve) => { setTimeout(resolve, 50); });
    expect(screen.queryByRole('region', { name: 'Preview' })).toBeNull();
    expect(api.sent('PUT', path)).toHaveLength(0);
  });

  it('explains a concurrent change and loads the current version on request', async () => {
    let version = 3;
    const api = workload(() => {
      version = 4;
      return refusal(409, 'stale_stream_version', 'The workload has changed.');
    }, () => recorded(version));
    const user = open('/workloads/ledger/manifest');
    await change(user);
    await confirm(user);
    expect(await screen.findByText(/Someone else changed this workload/)).toBeVisible();
    // The draft is kept until the user decides.
    expect(screen.getByLabelText<HTMLTextAreaElement>('Manifest (YAML)').value).toContain('staging');
    await user.click(screen.getByRole('button', { name: 'Load the current version' }));
    expect(await screen.findByText(/Version 4 is recorded/)).toBeVisible();
    expect(api.sent('PUT', path)).toHaveLength(1);
  });

  it('retries a lost answer with the same command ID', async () => {
    let calls = 0;
    const api = workload(() => {
      calls += 1;
      return calls === 1 ? new TypeError('Failed to fetch') : json(200, recorded(4), { 'Idempotency-Replayed': 'true' });
    });
    const user = open('/workloads/ledger/manifest');
    await change(user);
    await confirm(user);
    expect(await screen.findByText(/The result is unknown/)).toBeVisible();
    await confirm(user, 'Retry submission…');
    expect(await screen.findByText('The platform had already recorded this command as version 4.')).toBeVisible();
    const ids = api.sent('PUT', path).map((request) => request.headers.get('x-command-id'));
    expect(ids).toHaveLength(2);
    expect(ids[0]).toBe(ids[1]);
  });

  it('uses a new command ID for changed text', async () => {
    const api = workload(() => refusal(500, 'internal_error'));
    const user = open('/workloads/ledger/manifest');
    await change(user);
    await confirm(user);
    await screen.findByText(/The result is unknown/);
    await change(user);
    await confirm(user);
    await waitFor(() => expect(api.sent('PUT', path)).toHaveLength(2));
    const ids = api.sent('PUT', path).map((request) => request.headers.get('x-command-id'));
    expect(new Set(ids).size).toBe(2);
  });

  it('attaches a manifest to a registered workload at its current version', async () => {
    const api = fakeApi({
      'GET /v1/workloads/ledger': () => json(200, { name: 'ledger', owner: 'ledger-team' }),
      [`GET ${path}`]: () => refusal(404, 'manifest_not_found'),
      'GET /v1/workloads/ledger/execution': () => json(200, { ...execution('no_execution', 1), job_id: null, message_id: null }),
      [`POST ${validation}`]: () => json(200, { schema_valid: true, recorded: false, manifest: recorded(0).manifest }),
      [`PUT ${path}`]: () => json(200, recorded(2)),
    });
    const user = open('/workloads/ledger/manifest');
    expect(await screen.findByText(/No manifest is recorded/)).toBeVisible();
    await user.click(screen.getByRole('button', { name: 'Validate with the platform' }));
    await confirm(user);
    await screen.findByText('Recorded as version 2.');
    expect(api.sent('PUT', path)[0]?.headers.get('x-expected-stream-version')).toBe('1');
  });

  it('renders hostile text as text', async () => {
    fakeApi({ [`POST ${validation}`]: () => refusal(400, 'invalid_manifest', '<img src=x onerror="window.hacked=1">') });
    const user = open('/manifests/new');
    const area = await screen.findByLabelText('Manifest (YAML)');
    await user.clear(area);
    await user.paste('<script>window.hacked=1</script>: 1');
    await user.click(screen.getByRole('button', { name: 'Validate with the platform' }));
    expect(await screen.findByRole('alert')).toHaveTextContent('<img src=x');
    expect(document.querySelector('img, main script')).toBeNull();
    expect((window as unknown as { hacked?: number }).hacked).toBeUndefined();
  });
});
