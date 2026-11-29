import assert from 'node:assert/strict';
import { execFile, execFileSync } from 'node:child_process';
import { randomBytes, randomUUID } from 'node:crypto';
import { setTimeout as sleep } from 'node:timers/promises';
import { fileURLToPath } from 'node:url';
import { promisify } from 'node:util';
import { runPhase2Demo } from './phase2-demo.mjs';

const project = `fabric-execution-${randomBytes(6).toString('hex')}`;
const password = randomBytes(24).toString('hex');
const composeFile = fileURLToPath(new URL('../compose.yaml', import.meta.url));
const options = {encoding: 'utf8', env: {...process.env,
  API_PORT: '0', POSTGRES_PASSWORD: password, RUST_LOG: 'info', COMPOSE_PARALLEL_LIMIT: '1',
  WORKER_POLL_MS: '100', WORKER_LEASE_SECS: '4', WORKER_RETRY_BASE_MS: '2000', WORKER_RETRY_MAX_MS: '2000',
  WORKER_MAX_ATTEMPTS: '4', WORKER_CONCURRENCY: '2', WORKER_SHUTDOWN_SECS: '5',
}};
const docker = (...args) => execFileSync('docker', args, options).trim();
const execute = promisify(execFile);
const compose = (...args) => docker('compose', '--file', composeFile, '--project-name', project, '--profile', 'worker', ...args);
const sql = (...args) => ['db', 'psql', '-U', 'fabric', '-d', 'fabric', '-v', 'ON_ERROR_STOP=1', ...args];
const query = (statement) => compose('exec', '-T', ...sql('-Atc', statement));
const admin = (...args) => compose('run', '--rm', '--no-deps', '-T', 'worker', ...args);
const start = (count = '1') => compose('up', '--no-build', '--detach', '--wait', '--wait-timeout', '90', '--scale', `worker=${count}`, 'worker');

async function until(check, description) {
  const deadline = Date.now() + 30_000;
  while (Date.now() < deadline) {
    const result = await check();
    if (result) return result;
    await sleep(150);
  }
  assert.fail(description);
}

async function holdEffects() {
  compose('exec', '-d', '-e', 'PGAPPNAME=phase3-demo-blocker', ...sql('-c',
    'BEGIN; LOCK TABLE workload_desired_state IN ACCESS EXCLUSIVE MODE; SELECT pg_sleep(90);'));
  await until(() => query(`SELECT EXISTS (SELECT 1 FROM pg_locks l JOIN pg_stat_activity a USING (pid)
    WHERE a.application_name='phase3-demo-blocker' AND l.granted AND l.relation='workload_desired_state'::regclass)`) === 't', 'fixture did not acquire the effect lock');
}

const waitForBlockedEffect = () => until(() => query(`SELECT EXISTS (SELECT 1 FROM pg_locks
  WHERE relation='workload_desired_state'::regclass AND NOT granted)`) === 't', 'worker did not reach the blocked effect');

function releaseEffects() {
  assert.equal(query("SELECT pg_cancel_backend(pid) FROM pg_stat_activity WHERE application_name='phase3-demo-blocker'"), 't');
}

async function demo(base) {
  async function request(path, options = {}, status = 200) {
    const response = await fetch(`${base}${path}`, {...options, signal: AbortSignal.timeout(10_000)});
    assert.equal(response.status, status, path);
    return {body: await response.json(), headers: response.headers};
  }
  const read = async (path) => (await request(path)).body;
  const submit = (name, commandId = randomUUID(), correlationId = randomUUID()) => request('/v1/workload-manifests', {
    method: 'POST', headers: {'Content-Type': 'application/yaml', 'X-Command-Id': commandId, 'X-Correlation-Id': correlationId},
    body: `apiVersion: platform.fabric/v1\nkind: Workload\nmetadata: {name: ${name}, owner: demo-execution-team}\nspec: {environment: staging}\n`,
  }, 201);
  const status = (name) => read(`/v1/workloads/${name}/execution`);
  const waitState = (name, state) => until(async () => {
    const value = await status(name);
    return value.state === state && value;
  }, `${name} did not reach ${state}`);
  const receiptCount = (name) => query(`SELECT count(*) FROM execution_job_status WHERE stream_id = '${name}' AND disposition IS NOT NULL`);

  const commandId = randomUUID();
  const correlationId = randomUUID();
  const initialName = 'demo-execution-ledger';
  const initial = await submit(initialName, commandId, correlationId);
  const accepted = await status(initialName);
  assert.equal(accepted.state, 'accepted');
  assert.equal(query(`SELECT count(*) FROM execution_outbox o JOIN workload_events e ON e.event_id=o.source_event_id WHERE e.stream_id='${initialName}'`), '1');
  assert.match(admin('reconcile'), /dispatched=1/);
  const pending = await status(initialName);
  assert.equal(pending.state, 'pending');
  assert.equal(pending.job_id, accepted.message_id);
  start();
  const done = await waitState(initialName, 'succeeded');
  assert.equal(done.desired_state.environment, 'staging');
  assert.equal((await read(`/v1/jobs/${done.job_id}`)).correlation_id, correlationId);
  const replay = await submit(initialName, commandId);
  assert.equal(replay.headers.get('idempotency-replayed'), 'true');
  assert.deepEqual(replay.body, initial.body);
  assert.equal(receiptCount(initialName), '1');
  console.log('Accepted intent, durable dispatch, local reconciliation, and idempotent retry passed.');

  query(`CREATE FUNCTION phase3_demo_transient() RETURNS trigger LANGUAGE plpgsql AS $fixture$
    BEGIN
      IF NEW.stream_id = 'demo-execution-transient' THEN
        RAISE EXCEPTION 'phase3-transient-marker' USING ERRCODE = '40001';
      END IF;
      RETURN NEW;
    END; $fixture$;
    CREATE TRIGGER phase3_demo_transient BEFORE INSERT ON workload_desired_state
    FOR EACH ROW EXECUTE FUNCTION phase3_demo_transient()`);
  const transient = 'demo-execution-transient';
  await submit(transient);
  const retry = await waitState(transient, 'retry_scheduled');
  const delayed = await read(`/v1/jobs/${retry.job_id}`);
  assert.equal(delayed.error_class, 'transient_storage');
  assert.ok(delayed.eligible_at_ms > delayed.updated_at_ms);
  query('DROP TRIGGER phase3_demo_transient ON workload_desired_state; DROP FUNCTION phase3_demo_transient()');
  await waitState(transient, 'succeeded');
  assert.equal(receiptCount(transient), '1');
  console.log('Transient database failure rolled back and retried on its durable schedule.');

  await holdEffects();
  const interrupted = 'demo-execution-interrupted';
  await submit(interrupted);
  const worker = compose('ps', '--quiet', 'worker');
  await waitForBlockedEffect();
  assert.equal(query(`SELECT state FROM execution_job_status WHERE stream_id='${interrupted}'`), 'running');
  docker('kill', worker);
  releaseEffects();
  assert.equal(receiptCount(interrupted), '0');
  start();
  const recovered = await waitState(interrupted, 'succeeded');
  const attempts = (await read(`/v1/jobs/${recovered.job_id}/attempts`)).attempts;
  assert.deepEqual(attempts.map(attempt => [attempt.outcome, attempt.error_class]), [['retry_scheduled', 'lease_expired'], ['succeeded', null]]);
  assert.equal(receiptCount(interrupted), '1');
  console.log('Killed worker before commit. The expired lease recovered and a new attempt applied one effect.');

  await holdEffects();
  const draining = 'demo-execution-draining';
  const queued = 'demo-execution-queued';
  await submit(draining);
  await waitForBlockedEffect();
  const activeWorker = compose('ps', '--quiet', 'worker');
  const stopping = execute('docker', ['stop', '--time', '12', activeWorker], options);
  void stopping.catch(() => {});
  await until(() => docker('logs', activeWorker).includes('worker shutdown requested'), 'worker did not receive SIGTERM');
  await submit(queued);
  releaseEffects();
  await stopping;
  assert.equal(docker('inspect', '--format', '{{.State.ExitCode}}', activeWorker), '0');
  assert.equal((await status(draining)).state, 'succeeded');
  assert.equal((await status(queued)).state, 'accepted');
  console.log('Graceful shutdown drained the current attempt and left new intent queued.');

  const terminal = 'demo-execution-dead-letter';
  await submit(terminal);
  query(`UPDATE execution_outbox o SET schema_version=2 FROM workload_events e
    WHERE e.event_id=o.source_event_id AND e.stream_id='${terminal}'`);
  start('2');
  const workers = compose('ps', '--quiet', 'worker').split(/\r?\n/);
  assert.equal(workers.length, 2);
  for (const id of workers) assert.equal(docker('inspect', '--format', '{{.State.Running}}', id), 'true');
  const failed = await waitState(terminal, 'dead_lettered');
  await waitState(queued, 'succeeded');
  const dead = (await read('/v1/jobs/dead-letter')).jobs.find(job => job.job_id === failed.job_id);
  assert.equal(dead?.error_class, 'unsupported_handler');
  assert.equal(dead.attempt_count, 1);
  assert.equal(receiptCount(terminal), '0');
  query(`UPDATE execution_outbox o SET schema_version=1 FROM workload_events e
    WHERE e.event_id=o.source_event_id AND e.stream_id='${terminal}'`);
  assert.match(admin('requeue', failed.job_id), /requeued/);
  await waitState(terminal, 'succeeded');
  assert.deepEqual((await read(`/v1/jobs/${failed.job_id}/attempts`)).attempts.map(a => a.outcome), ['dead_lettered', 'succeeded']);
  assert.equal(receiptCount(terminal), '1');
  console.log('Two workers active. Dead letter inspected and requeued with earlier failure evidence preserved.');

  await runPhase2Demo(base, () => compose('exec', '-T', 'api', 'platform-api', 'rebuild-projection'));
  const logs = compose('logs', '--no-color', 'worker');
  assert.ok(!logs.includes(password), 'worker logged a database credential');
  for (const marker of ['phase3-transient-marker', 'demo-execution-team']) {
    assert.ok(!logs.includes(marker), 'worker logged a fixture value');
  }
}

try {
  console.log(`Starting disposable execution demo ${project}.`);
  compose('config', '--quiet');
  compose('build', '--build-arg', `CARGO_BUILD_JOBS=${process.env.CARGO_BUILD_JOBS ?? '1'}`);
  compose('up', '--no-build', '--detach', '--wait', '--wait-timeout', '90', 'api');
  const published = compose('port', 'api', '8080');
  assert.match(published, /^127\.0\.0\.1:\d+$/);
  await demo(`http://${published}`);
} finally {
  compose('down', '--volumes', '--remove-orphans');
}
