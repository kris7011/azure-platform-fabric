import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import { randomBytes, randomUUID } from 'node:crypto';
import { readFileSync } from 'node:fs';
import { pathToFileURL } from 'node:url';

export async function runPhase2Demo(base, rebuild) {
  const suffix = randomBytes(5).toString('hex');
  const name = `synthetic-ledger-${suffix}`;
  const owner = `demo-ledger-team-${suffix}`;
  const workloadPath = `/v1/workloads/${name}`;
  const manifestPath = `${workloadPath}/manifest`;
  const eventsPath = `${workloadPath}/events`;
  const submitPath = '/v1/workload-manifests';
  const submitId = randomUUID();
  const updateId = randomUUID();
  const correlationId = randomUUID();
  const load = file => readFileSync(new URL(`../examples/workloads/${file}.yaml`, import.meta.url), 'utf8')
    .replace('synthetic-ledger', name).replace('demo-ledger-team', owner);
  const original = load('ledger');
  const staging = load('ledger-staging');

  async function request(method, path, status, command) {
    const response = await fetch(`${base}${path}`, {method, ...command, signal: AbortSignal.timeout(15_000)});
    assert.equal(response.status, status, `${method} ${path}`);
    const body = await response.json();
    const correlation = response.headers.get('x-correlation-id');
    assert.match(correlation, /^[0-9a-f]{8}(?:-[0-9a-f]{4}){3}-[0-9a-f]{12}$/);
    if (body.error) assert.equal(body.error.correlation_id, correlation);
    return {body, headers: response.headers};
  }

  function command(commandId, body, extras = {}) {
    return {body, headers: {'Content-Type': 'application/yaml', 'X-Command-Id': commandId, ...extras}};
  }

  const rejected = await request('POST', submitPath, 400, command(submitId, load('invalid-duplicate-owner')));
  assert.equal(rejected.body.error.code, 'invalid_manifest');
  assert.equal((await request('GET', workloadPath, 404)).body.error.code, 'workload_not_found');
  const created = await request('POST', submitPath, 201, command(submitId, original, {'X-Correlation-Id': correlationId}));
  assert.equal(created.headers.get('location'), manifestPath);
  assert.equal(created.headers.get('x-correlation-id'), correlationId);
  assert.equal(created.headers.get('idempotency-replayed'), 'false');
  assert.equal(created.body.stream_version, 1);
  assert.deepEqual((await request('GET', workloadPath, 200)).body, {name, owner});
  assert.deepEqual((await request('GET', manifestPath, 200)).body, created.body);

  const expected = {'X-Expected-Stream-Version': '1'};
  const updated = await request('PUT', manifestPath, 200, command(updateId, staging, expected));
  assert.equal(updated.body.stream_version, 2);
  assert.equal(updated.body.manifest.spec.environment, 'staging');
  const stale = await request('PUT', manifestPath, 409, command(randomUUID(), original, expected));
  assert.equal(stale.body.error.code, 'stale_stream_version');
  const retried = await request('PUT', manifestPath, 200, command(updateId, staging, expected));
  assert.equal(retried.headers.get('idempotency-replayed'), 'true');
  assert.deepEqual(retried.body, updated.body);
  assert.equal((await request('PUT', manifestPath, 409, command(updateId, original, expected))).body.error.code, 'command_id_conflict');

  const firstPage = (await request('GET', `${eventsPath}?limit=1`, 200)).body;
  assert.equal(firstPage.next_after_version, 1);
  assert.equal(firstPage.events[0].event_type, 'WorkloadManifestSubmitted');
  assert.equal(firstPage.events[0].correlation_id, correlationId);
  const nextPage = (await request('GET', `${eventsPath}?limit=1&after_version=1`, 200)).body;
  assert.equal(nextPage.next_after_version, null);
  assert.equal(nextPage.events[0].event_type, 'WorkloadManifestUpdated');

  await rebuild();
  assert.deepEqual((await request('GET', manifestPath, 200)).body, updated.body);
  assert.deepEqual((await request('GET', eventsPath, 200)).body.events, [...firstPage.events, ...nextPage.events]);
  console.log(`Phase 2 passed for ${name}: manifest validation, projection, versioned update, retry, history and rebuild.`);
  return {name, owner};
}

if (process.argv[1] && pathToFileURL(process.argv[1]).href === import.meta.url) {
  const port = execFileSync('docker', ['compose', 'port', 'api', '8080'], {encoding: 'utf8'}).trim();
  assert.match(port, /^127\.0\.0\.1:\d+$/);
  await runPhase2Demo(`http://${port}`, () => {
    execFileSync('docker', ['compose', 'exec', '-T', 'api', 'platform-api', 'rebuild-projection'], {stdio: 'inherit'});
  });
}
