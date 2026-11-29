import assert from 'node:assert/strict';
import { execFile, execFileSync } from 'node:child_process';
import { randomBytes, randomUUID } from 'node:crypto';
import { setTimeout as sleep } from 'node:timers/promises';
import { fileURLToPath } from 'node:url';
import { promisify } from 'node:util';
import { runPhase2Demo } from './phase2-demo.mjs';

const execute = promisify(execFile);
const project = `fabric-smoke-${randomBytes(8).toString('hex')}`;
const password = randomBytes(24).toString('hex');
const composeFile = fileURLToPath(new URL('../compose.yaml', import.meta.url));
const composeArgs = ['compose', '--file', composeFile, '--project-name', project, '--profile', 'worker'];
const options = {
  encoding: 'utf8',
  env: {
    ...process.env,
    API_PORT: '0',
    COMPOSE_PARALLEL_LIMIT: process.env.COMPOSE_PARALLEL_LIMIT ?? '1',
    POSTGRES_PASSWORD: password,
    RUST_LOG: 'info,sqlx=trace,sqlx_core=trace,sqlx_postgres=trace',
  },
};
const docker = (...args) => execFileSync('docker', args, options).trim();
const compose = (...args) => docker(...composeArgs, ...args);
const psql = ['db', 'psql', '-U', 'fabric', '-d', 'fabric', '-v', 'ON_ERROR_STOP=1'];
const query = (sql) => compose('exec', '-T', ...psql, '-Atc', sql);

async function waitFor(check, description, timeout = 15_000) {
  const deadline = Date.now() + timeout;
  while (Date.now() < deadline) {
    if (await check()) return;
    await sleep(200);
  }
  assert.fail(description);
}

async function lockTable(table, session) {
  // Only fixed fixture names are passed to this helper in the isolated database.
  compose('exec', '-d', '-e', `PGAPPNAME=${session}`, ...psql, '-c',
    `BEGIN; LOCK TABLE ${table} IN ACCESS EXCLUSIVE MODE; SELECT pg_sleep(90); COMMIT;`);
  await waitFor(() => query(`SELECT EXISTS (
    SELECT 1 FROM pg_locks l JOIN pg_stat_activity a USING (pid)
    WHERE l.relation = '${table}'::regclass AND l.mode = 'AccessExclusiveLock'
      AND l.granted AND a.application_name = '${session}'
  )`) === 't', `fixture failed to lock ${table}`);
}

function releaseTable(session) {
  assert.equal(query(`SELECT pg_cancel_backend(pid) FROM pg_stat_activity
    WHERE application_name = '${session}'`), 't');
}

async function waitForBlockedQuery(table) {
  await waitFor(() => query(`SELECT EXISTS (
    SELECT 1 FROM pg_locks WHERE relation = '${table}'::regclass AND NOT granted
  )`) === 't', `API did not wait for ${table}`);
}

async function smoke() {
  const published = compose('port', 'api', '8080');
  assert.match(published, /^127\.0\.0\.1:\d+$/);
  const base = `http://${published}`;

  async function request(method, path, expectedStatus, init = {}) {
    const response = await fetch(base + path, {...init, method, signal: AbortSignal.timeout(15_000)});
    assert.equal(response.status, expectedStatus, `${method} ${path}`);
    const body = await response.json();
    const correlation = response.headers.get('x-correlation-id');
    assert.match(correlation, /^[0-9a-f]{8}(?:-[0-9a-f]{4}){3}-[0-9a-f]{12}$/);
    if (body.error) assert.equal(body.error.correlation_id, correlation);
    return {body, headers: response.headers, correlation};
  }

  assert.equal(query('SELECT current_database()'), 'fabric');
  assert.equal(query('SELECT EXISTS (SELECT 1 FROM _sqlx_migrations WHERE version = 1 AND success)'), 't');
  assert.equal(query('SELECT EXISTS (SELECT 1 FROM _sqlx_migrations WHERE version = 2 AND success)'), 't');
  assert.equal(query('SELECT EXISTS (SELECT 1 FROM _sqlx_migrations WHERE version = 3 AND success)'), 't');
  assert.equal(query("SELECT to_regclass('public.workload_projection')"), 'workload_projection');
  const database = compose('ps', '--quiet', 'db');
  assert.equal(docker('inspect', '--format', '{{len .HostConfig.PortBindings}}', database), '0');
  const api = compose('ps', '--quiet', 'api');
  const worker = compose('ps', '--quiet', 'worker');
  const [instruction, ...probe] = JSON.parse(docker('inspect', '--format', '{{json .Config.Healthcheck.Test}}', api));
  assert.equal(instruction, 'CMD');
  for (const container of [api, worker]) {
    assert.equal(docker('inspect', '--format', '{{.Config.User}}', container), '10001:10001');
    assert.match(docker('inspect', '--format', '{{json .HostConfig.CapDrop}}', container), /ALL/i);
    assert.match(docker('inspect', '--format', '{{json .HostConfig.SecurityOpt}}', container), /no-new-privileges/);
  }

  const record = {name: 'smoke-catalog', owner: 'smoke-platform'};
  const recordPath = `/v1/workloads/${record.name}`;
  const requestId = randomUUID();
  const markerPath = '/rejected-sensitive-marker';
  const markerId = 'rejected-correlation-marker';
  const json = (payload) => ({headers: {'Content-Type': 'application/json'}, body: payload});
  assert.deepEqual((await request('GET', '/health/live', 200)).body, {status: 'live'});
  assert.deepEqual((await request('GET', '/health/ready', 200)).body, {status: 'ready'});
  docker('exec', api, ...probe);
  assert.equal((await request('GET', recordPath, 404)).body.error.code, 'workload_not_found');
  const created = await request('POST', '/v1/workloads', 201, {
    body: JSON.stringify(record),
    headers: {'Content-Type': 'application/json', 'X-Correlation-Id': requestId.toUpperCase()},
  });
  assert.equal(created.correlation, requestId);
  assert.equal(created.headers.get('location'), recordPath);
  assert.deepEqual(created.body, record);
  assert.equal((await request('POST', '/v1/workloads', 409, json(JSON.stringify({...record, owner: 'other-team'})))).body.error.code, 'workload_exists');
  assert.deepEqual((await request('GET', recordPath, 200)).body, record);

  for (const [input, status, code] of [
    [json('{'), 400, 'invalid_json'],
    [json(JSON.stringify({...record, extra: true})), 400, 'invalid_json'],
    [json(JSON.stringify({...record, name: 'Invalid--Name'})), 422, 'invalid_name'],
    [json(JSON.stringify({...record, owner: 'Invalid'})), 422, 'invalid_owner'],
    [{body: JSON.stringify(record)}, 415, 'unsupported_media_type'],
    [json('a'.repeat(4097)), 413, 'payload_too_large'],
  ]) {
    assert.equal((await request('POST', '/v1/workloads', status, input)).body.error.code, code);
  }
  const wrongMethod = await request('GET', '/v1/workloads', 405);
  assert.equal(wrongMethod.headers.get('allow'), 'POST');
  assert.equal(wrongMethod.body.error.code, 'method_not_allowed');
  assert.equal((await request('GET', markerPath, 404, {
    headers: {'X-Correlation-Id': markerId},
  })).body.error.code, 'route_not_found');
  console.log('HTTP contract, migrations, and container boundaries passed.');
  const intent = await runPhase2Demo(base, () => compose('exec', '-T', 'api', 'platform-api', 'rebuild-projection'));
  await waitFor(async () => (await request('GET', `/v1/workloads/${intent.name}/execution`, 200)).body.state === 'succeeded', 'worker did not execute manifest');

  compose('stop', 'db');
  assert.equal((await request('GET', '/health/live', 200)).body.status, 'live');
  assert.equal((await request('GET', '/health/ready', 503)).body.error.code, 'not_ready');
  assert.throws(() => docker('exec', api, ...probe), {status: 1});
  assert.equal((await request('GET', recordPath, 500)).body.error.code, 'internal_error');
  compose('up', '--no-build', '--detach', '--wait', '--wait-timeout', '90', 'db');
  await waitFor(async () => {
    const response = await fetch(base + '/health/ready', {signal: AbortSignal.timeout(2_000)});
    await response.text();
    return response.status === 200;
  }, 'readiness did not recover');
  assert.deepEqual((await request('GET', recordPath, 200)).body, record);
  const recovered = await runPhase2Demo(base, () => compose('exec', '-T', 'api', 'platform-api', 'rebuild-projection'));
  await waitFor(async () => (await request('GET', `/v1/workloads/${recovered.name}/execution`, 200)).body.state === 'succeeded', 'worker did not recover after the database outage');
  console.log('Database outage, readiness recovery, and persistence passed.');

  await lockTable('_sqlx_migrations', 'smoke-migration-lock');
  const startup = compose('run', '--detach', '--no-deps', '-T', '--name', `${project}-startup`, 'api');
  await waitForBlockedQuery('_sqlx_migrations');
  assert.equal(docker('inspect', '--format', '{{.State.Running}}', startup), 'true');
  docker('stop', '--time', '7', startup);
  assert.equal(docker('inspect', '--format', '{{.State.ExitCode}}', startup), '0');
  releaseTable('smoke-migration-lock');
  console.log('Shutdown during migration passed.');

  await lockTable('workload_projection', 'smoke-workload-lock');
  const drainId = randomUUID();
  const draining = request('GET', recordPath, 200, {headers: {'X-Correlation-Id': drainId}});
  // Keep early failures handled until the request and shutdown are awaited together.
  void draining.catch(() => {});
  await waitForBlockedQuery('workload_projection');
  const stopping = execute('docker', ['stop', '--time', '15', api], options);
  void stopping.catch(() => {});
  await waitFor(() => docker('logs', api).includes('shutdown requested'), 'API did not receive SIGTERM', 8_000);
  releaseTable('smoke-workload-lock');
  const [drained] = await Promise.all([draining, stopping]);
  assert.deepEqual(drained.body, record);
  docker('stop', worker);
  for (const container of [api, worker]) {
    assert.equal(docker('inspect', '--format', '{{.State.ExitCode}}', container), '0');
  }
  assert.match(docker('logs', worker), /worker stopped/);
  assert.ok(!docker('logs', worker).includes(password), 'worker log contained a database credential');
  const apiLogs = docker('logs', api);
  const entries = apiLogs.split(/\r?\n/).map(line => JSON.parse(line));
  const registration = entries.find(entry => entry.span?.correlation_id === requestId);
  assert.equal(registration?.span?.route, '/v1/workloads');
  assert.equal(registration?.fields?.status, 201);
  assert.equal(typeof registration?.fields?.duration_ms, 'number');
  const signal = entries.findIndex(entry => entry.fields?.message === 'shutdown requested');
  const drainedLog = entries.findIndex(entry => entry.span?.correlation_id === drainId);
  const stopped = entries.findIndex(entry => entry.fields?.message === 'API stopped');
  assert.ok(signal >= 0 && signal < drainedLog && drainedLog < stopped);
  for (const excluded of [password, markerPath, markerId, record.owner, intent.name, intent.owner, 'sqlx_core']) {
    assert.ok(!apiLogs.includes(excluded), 'application log contained an excluded value');
  }
  console.log('In-flight request drain, worker shutdown, and log redaction passed.');
}

try {
  console.log(`Starting disposable Compose project ${project}.`);
  compose('config', '--quiet');
  compose('build', '--build-arg', `CARGO_BUILD_JOBS=${process.env.CARGO_BUILD_JOBS ?? '1'}`);
  compose('up', '--no-build', '--detach', '--wait', '--wait-timeout', '90');
  await smoke();
} finally {
  compose('down', '--volumes', '--remove-orphans');
}
