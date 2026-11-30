// Observability and recovery drill against real local services. Every wait is a bounded poll.
import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import { generateKeyPairSync, randomBytes, randomUUID, sign } from 'node:crypto';
import { appendFileSync, chmodSync, copyFileSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { setTimeout as sleep } from 'node:timers/promises';
import { fileURLToPath } from 'node:url';
import { adminFor, backup, dataLoss, dropRestore, newRestoreName, report, restore, RecoveryError, Server, sourceState, verifyBackup, verifyRestore } from './recovery.mjs';
import { verifyEvidence } from './verify-evidence.mjs';

const root = fileURLToPath(new URL('..', import.meta.url));
const folder = mkdtempSync(join(tmpdir(), 'fabric-phase6-'));
const mount = join(folder, 'mount');
const override = join(folder, 'compose.json');
const restoreOverride = join(folder, 'restore.json');
const project = `fabric-phase6-${randomBytes(6).toString('hex')}`;
const restoreProject = `${project}-restore`;
const source = (...parts) => readFileSync(join(root, ...parts), 'utf8');
const secrets = {postgres: randomBytes(24).toString('hex'), grafana: randomBytes(24).toString('hex'), restore: randomBytes(24).toString('hex')};
const environment = (password) => ({...process.env, POSTGRES_PASSWORD: password, GRAFANA_ADMIN_PASSWORD: secrets.grafana,
  API_PORT: '0', GRAFANA_PORT: '0', COMPOSE_PARALLEL_LIMIT: '1', RUST_LOG: 'info', TELEMETRY_SAMPLE_RATIO: '1',
  TELEMETRY_METRIC_INTERVAL_MS: '1000', TELEMETRY_STATE_INTERVAL_MS: '1000',
  WORKER_POLL_MS: '100', WORKER_LEASE_SECS: '4', WORKER_RETRY_BASE_MS: '1000', WORKER_RETRY_MAX_MS: '1000', WORKER_CONCURRENCY: '2'});
// Compose reports its progress on stderr. It is captured and shown only by a failing command.
const options = {cwd: root, encoding: 'utf8', maxBuffer: 16 * 1024 * 1024, env: environment(secrets.postgres), stdio: ['ignore', 'pipe', 'pipe']};
const restoreOptions = {...options, env: environment(secrets.restore)};
const docker = (...args) => execFileSync('docker', args, options).trim();
const files = [join(root, 'compose.yaml'), join(root, 'compose.observability.yaml'), override];
const compose = (...args) => docker('compose', '--project-name', project, ...files.flatMap(file => ['-f', file]), '--profile', 'worker', ...args);
const restoreFiles = [join(root, 'compose.yaml'), restoreOverride];
const restoreCompose = (...args) => execFileSync('docker', ['compose', '--project-name', restoreProject,
  ...restoreFiles.flatMap(file => ['-f', file]), ...args], restoreOptions).trim();
const psql = (...args) => ['db', 'psql', '-U', 'fabric', '-d', 'fabric', '-v', 'ON_ERROR_STOP=1', ...args];
const query = (sql) => compose('exec', '-T', ...psql('-Atc', sql));
const admin = (...args) => compose('exec', '-T', 'api', 'platform-api', ...args);
const container = (service) => compose('ps', '--quiet', service);
const step = (number, text) => console.log(`\n[${String(number).padStart(2)}] ${text}`);
const show = (label, value) => console.log(`     ${label}: ${value}`);
const seconds = (ms) => `${(ms / 1000).toFixed(1)} s`;
let origin;
let grafana;

// Synthetic identities. The keys exist only in this process.
const targets = JSON.parse(source('infra', 'azure', 'targets.example.json'));
const [audience, client] = [randomUUID(), randomUUID()];
const [ledgerTeam, paymentsTeam] = ['demo-ledger-team', 'demo-payments-team'];
const identity = (permissions, ...teams) => ({object_id: randomUUID(), permissions, teams});
const actors = {
  author: identity(['reader', 'contributor', 'planner'], ledgerTeam, paymentsTeam),
  evaluator: identity(['policy_evaluator', 'governance_reader'], ledgerTeam),
  requester: identity(['exception_requester'], ledgerTeam),
  reviewer: identity(['exception_approver'], ledgerTeam),
  approver: identity(['reader', 'approver'], ledgerTeam),
  operator: identity(['reader', 'operator'], ledgerTeam),
  auditor: identity(['auditor']),
};
const {publicKey, privateKey} = generateKeyPairSync('rsa', {modulusLength: 2048});

function bearer(subject) {
  const now = Math.floor(Date.now() / 1000);
  const tenant = targets.tenant_id;
  const fields = {ver: '2.0', tid: tenant, iss: `https://login.microsoftonline.com/${tenant}/v2.0`, aud: audience, azp: client,
    sub: subject.object_id, oid: subject.object_id, exp: now + 300, nbf: now - 10, scp: 'Fabric.Access'};
  const encode = (value) => Buffer.from(JSON.stringify(value)).toString('base64url');
  const input = `${encode({alg: 'RS256', kid: 'phase6-demo'})}.${encode(fields)}`;
  return `Bearer ${input}.${sign('RSA-SHA256', Buffer.from(input), privateKey).toString('base64url')}`;
}

async function request(actor, path, {method = 'GET', body, headers = {}, status = 200, code, base = origin} = {}) {
  if (actor) headers.Authorization = bearer(actor);
  if (body && typeof body !== 'string') {
    headers['Content-Type'] = 'application/json';
    body = JSON.stringify(body);
  }
  const response = await fetch(`${base}${path}`, {method, headers, body, signal: AbortSignal.timeout(15_000)});
  const result = await response.json();
  assert.equal(response.status, status, `${method} ${path} ${result.error?.code ?? ''}`);
  if (code) assert.equal(result.error.code, code);
  return {result, headers: response.headers};
}
const post = async (actor, path, body, status = 201, code) => (await request(actor, path, {method: 'POST', body, status, code})).result;

async function until(description, check, limit = 60_000) {
  const deadline = performance.now() + limit;
  let failure;
  while (performance.now() < deadline) {
    try {
      const result = await check();
      if (result) return result;
      failure = undefined;
    } catch (error) {
      failure = error;
    }
    await sleep(250);
  }
  throw new Error(`Timed out: ${description}`, {cause: failure});
}

const manifest = (name, owner, stage) =>
  `apiVersion: platform.fabric/v1\nkind: Workload\nmetadata: {name: ${name}, owner: ${owner}}\nspec: {environment: ${stage}}\n`;

async function submit(name, {owner = ledgerTeam, stage = 'staging', trace, command = randomUUID(), status = 201, code, base} = {}) {
  const headers = {'Content-Type': 'application/yaml', 'X-Command-Id': command};
  if (trace) Object.assign(headers, {traceparent: trace, tracestate: 'vendor=private-state', baggage: 'tenant=private-baggage'});
  return request(actors.author, '/v1/workload-manifests', {method: 'POST', body: manifest(name, owner, stage), headers, status, code, base});
}
const execution = async (name) => (await request(actors.author, `/v1/workloads/${name}/execution`)).result;
const succeeded = (name) => until(`${name} did not succeed`, async () => {
  const state = await execution(name);
  return state.state === 'succeeded' && state;
});

async function viaGrafana(path) {
  const credentials = Buffer.from(`admin:${secrets.grafana}`).toString('base64');
  const response = await fetch(`${grafana}${path}`, {headers: {Authorization: `Basic ${credentials}`, Accept: 'application/json'}, signal: AbortSignal.timeout(10_000)});
  if (!response.ok) throw new Error(`Grafana answered ${response.status}`);
  return response.json();
}

async function prometheus(expression) {
  const path = `/api/datasources/proxy/uid/fabric-prometheus/api/v1/query?query=${encodeURIComponent(expression)}`;
  const body = await viaGrafana(path);
  assert.equal(body.status, 'success');
  return body.data.result;
}
/// The single value of an expression, or undefined when Prometheus has no such series.
async function value(expression) {
  const result = await prometheus(expression);
  assert.ok(result.length <= 1, `${expression} returned ${result.length} series`);
  return result.length ? Number(result[0].value[1]) : undefined;
}
const reaches = (expression, accept, limit) => until(`${expression} did not reach the expected value`, async () => {
  const current = await value(expression);
  return current !== undefined && accept(current) && {current};
}, limit).then(({current}) => current);
const firing = (alert, limit = 120_000) => until(`${alert} did not fire`,
  async () => (await prometheus(`ALERTS{alertname="${alert}", alertstate="firing"}`)).length > 0, limit);
const quiet = (alert, limit = 120_000) => until(`${alert} did not end`,
  async () => (await prometheus(`ALERTS{alertname="${alert}", alertstate="firing"}`)).length === 0, limit);

const hex = (id) => /^[0-9a-f]+$/.test(id ?? '') && [16, 32].includes(id.length) ? id : Buffer.from(id ?? '', 'base64').toString('hex');
async function trace(id) {
  const body = await viaGrafana(`/api/datasources/proxy/uid/fabric-tempo/api/traces/${id}`);
  const plain = (attributes = []) => Object.fromEntries(attributes.map(({key, value: item}) => [key, String(Object.values(item)[0])]));
  return (body.batches ?? body.trace?.resourceSpans ?? []).flatMap(batch => batch.scopeSpans.flatMap(scope => scope.spans.map(span => ({
    name: span.name, id: hex(span.spanId), parent: hex(span.parentSpanId), kind: span.kind, service: plain(batch.resource.attributes)['service.name'],
    resource: plain(batch.resource.attributes), attributes: plain(span.attributes), state: span.traceState ?? '', links: span.links ?? [], events: span.events ?? []}))));
}
const newTrace = () => randomBytes(16).toString('hex');
const traceparent = (id) => `00-${id}-${randomBytes(8).toString('hex')}-01`;

function prepare() {
  mkdirSync(mount);
  const {n, e} = publicKey.export({format: 'jwk'});
  const now = new Date();
  const month = (offset) => new Date(Date.UTC(now.getUTCFullYear(), now.getUTCMonth() + offset, 1)).toISOString().slice(0, 7);
  const rebase = (text) => text.replaceAll('2026-12-01', `${month(1)}-01`).replaceAll('2026-11', month(0));
  const violating = JSON.parse(source('crates', 'platform-api', 'tests', 'fixtures', 'workload.json'));
  violating.resources.storage.properties.template.resources[0].properties.allowSharedKeyAccess = true;
  const content = {
    'identity.json': JSON.stringify({tenant_id: targets.tenant_id, audience, allowed_clients: [client],
      keys: [{kid: 'phase6-demo', kty: 'RSA', alg: 'RS256', n, e}], principals: Object.values(actors)}),
    'targets.json': JSON.stringify(targets),
    'violating.json': JSON.stringify(violating),
    'policy.json': source('infra', 'azure', 'governance', 'policy-bundle.json'),
    'costs.json': rebase(source('examples', 'finops', 'synthetic-costs.v1.json')),
    'allocation.json': source('examples', 'finops', 'allocation-policy.v1.json'),
    'budgets.json': rebase(source('examples', 'finops', 'budgets.v1.json')),
  };
  chmodSync(mount, 0o755);
  for (const [name, text] of Object.entries(content)) {
    writeFileSync(join(mount, name), text);
    chmodSync(join(mount, name), 0o644);
  }
  const settings = {API_AUTH_MODE: 'entra', API_AUTH_CONFIG: '/phase6/identity.json', AZURE_PLAN_TARGETS: '/phase6/targets.json',
    AZURE_PLAN_TEMPLATE: '/phase6/violating.json', GOVERNANCE_MODE: 'enforced', GOVERNANCE_POLICY: '/phase6/policy.json'};
  const volumes = [{type: 'bind', source: mount, target: '/phase6', read_only: true, bind: {create_host_path: false}}];
  writeFileSync(override, JSON.stringify({services: {api: {environment: settings, volumes}}}));
  // The second project reuses the images of the first one and stores nothing outside its own volume.
  const images = Object.fromEntries(['db', 'api', 'worker'].map(service => [service, {image: `${project}-${service}`}]));
  const servable = (database) => JSON.stringify({services: {...images, api: {...images.api, volumes, environment: {...settings,
    DATABASE_URL: `postgresql://fabric:\${POSTGRES_PASSWORD}@db:5432/${database}?sslmode=disable`}}}});
  writeFileSync(restoreOverride, servable('fabric'));
  return {period: month(0), servable};
}

function connect() {
  const published = (service, port) => {
    const address = compose('port', service, port);
    assert.match(address, /^127\.0\.0\.1:\d+$/);
    return `http://${address}`;
  };
  origin = published('api', '8080');
  grafana = published('grafana', '3000');
}

async function environmentChecks() {
  step(1, 'Start an isolated observability environment.');
  show('project', project);
  step(2, 'Verify the collector, Prometheus, Tempo and Grafana.');
  for (const service of ['db', 'api', 'otel-collector', 'prometheus', 'tempo', 'grafana']) {
    assert.equal(docker('inspect', '--format', '{{.State.Health.Status}}', container(service)), 'healthy', service);
  }
  for (const service of ['db', 'worker', 'otel-collector', 'prometheus', 'tempo']) {
    const bindings = JSON.parse(docker('inspect', '--format', '{{json .HostConfig.PortBindings}}', container(service)));
    assert.deepEqual(bindings ?? {}, {}, `${service} publishes a host port`);
  }
  for (const service of ['otel-collector', 'prometheus', 'tempo', 'grafana']) {
    const host = JSON.parse(docker('inspect', '--format', '{{json .HostConfig}}', container(service)));
    assert.ok(host.ReadonlyRootfs && host.CapDrop.includes('ALL') && host.SecurityOpt.some(item => item.startsWith('no-new-privileges')), service);
  }
  for (const network of ['ingest', 'telemetry']) assert.equal(docker('network', 'inspect', '--format', '{{.Internal}}', `${project}_${network}`), 'true');
  const anonymous = await fetch(`${grafana}/api/search`, {signal: AbortSignal.timeout(5_000)});
  assert.equal(anonymous.status, 401);
  for (const uid of ['fabric-prometheus', 'fabric-tempo']) {
    const health = await until(`data source ${uid}`, async () => (await viaGrafana(`/api/datasources/uid/${uid}/health`)).status === 'OK' && uid);
    show('data source', health);
  }
  const boards = {};
  for (const uid of ['fabric-overview', 'fabric-execution', 'fabric-governance', 'fabric-slo']) {
    const {dashboard, meta} = await viaGrafana(`/api/dashboards/uid/${uid}`);
    assert.ok(meta.provisioned && dashboard.panels.length > 5, uid);
    boards[uid] = dashboard;
  }
  show('dashboards', Object.values(boards).map(board => board.title).join(', '));
  for (const job of ['fabric', 'otel-collector', 'tempo']) await reaches(`up{job="${job}"}`, current => current === 1);
  for (const role of ['api', 'worker']) await reaches(`count(fabric_process_up{role="${role}"})`, current => current === 1);
  return boards;
}

async function traceAndMetrics() {
  step(3, 'Submit a workload with a valid W3C trace context.');
  const id = newTrace();
  const {headers} = await submit('phase5-ledger', {stage: 'development', trace: traceparent(id)});
  const correlation = headers.get('x-correlation-id');
  assert.notEqual(correlation.replaceAll('-', ''), id);
  show('trace', id);
  show('correlation', `${correlation} (kept separate)`);
  step(4, 'Retrieve the durable execution result.');
  const done = await succeeded('phase5-ledger');
  show('job', `${done.job_id} ${done.state}`);

  step(5, 'Query actual API request metrics.');
  const submissions = await reaches('sum(http_server_request_duration_seconds_count{http_route="/v1/workload-manifests", outcome="success"})', current => current >= 1);
  show('submissions', submissions);
  await request(undefined, '/v1/workloads/phase5-ledger', {status: 401});
  await reaches('sum(http_server_request_duration_seconds_count{http_route="/v1/workloads/{name}", outcome="unauthenticated"})', current => current === 1);
  assert.equal(await value('sum(fabric_api_sli_requests_total{result="bad"})'), 0);
  show('unauthenticated request', 'counted as a client outcome, outside the indicators');

  step(6, 'Query actual execution metrics.');
  for (const [expression, expected] of [
    ['sum(fabric_events_appended_total{event_type="WorkloadManifestSubmitted"})', 1],
    ['sum(fabric_execution_dispatched_total)', 1],
    ['sum(fabric_execution_attempts_total{outcome="applied"})', 1],
    ['sum(fabric_execution_completed_total{outcome="succeeded"})', 1],
    ['fabric:outbox_pending:max', 0],
    ['sum(fabric:projection_discrepancies:max)', 0],
  ]) show(expression, await reaches(expression, current => current === expected));

  step(7, 'Retrieve the matching distributed trace from Tempo.');
  const expectedSpans = ['POST /v1/workload-manifests', 'command.execute', 'event.persist', 'projection.update', 'outbox.enqueue',
    'transaction.commit', 'execution.attempt', 'execution.handle', 'execution.settle'];
  const spans = await until('the trace is incomplete', async () => {
    const found = await trace(id);
    return expectedSpans.every(name => found.some(span => span.name === name)) && found;
  });
  assert.equal(spans.length, expectedSpans.length);
  for (const span of spans) show(span.service, span.name);
  step(8, 'Verify the asynchronous API-to-worker linkage.');
  const one = (name) => spans.find(span => span.name === name);
  assert.equal(one('execution.attempt').parent, one('outbox.enqueue').id);
  assert.equal(one('outbox.enqueue').parent, one('event.persist').id);
  assert.equal(one('event.persist').parent, one('command.execute').id);
  assert.equal(one('command.execute').parent, one('POST /v1/workload-manifests').id);
  assert.equal(one('execution.settle').parent, one('execution.attempt').id);
  assert.equal(one('outbox.enqueue').service, 'platform-api');
  assert.equal(one('execution.attempt').service, 'platform-worker');
  assert.equal(one('execution.settle').attributes['fabric.attempt.result'], 'applied');
  const exported = JSON.stringify(spans);
  for (const hidden of ['private-state', 'private-baggage', ledgerTeam, 'phase5-ledger', actors.author.object_id, secrets.postgres, 'eyJ']) {
    assert.ok(!exported.includes(hidden), 'a span carries private data');
  }
  assert.ok(spans.every(span => span.state === '' && span.events.length === 0));
  show('linkage', 'outbox.enqueue in platform-api is the parent of execution.attempt in platform-worker');
}

async function governance(period) {
  step(9, 'Exercise authenticated governance and FinOps operations.');
  const ledger = '/v1/workloads/phase5-ledger';
  const plan = await post(actors.author, `${ledger}/azure-plans`, {stream_version: 1}, 200);
  const path = `${ledger}/azure-plans/${plan.id}`;
  const evaluate = () => post(actors.evaluator, `${path}/policy-evaluations`, {});
  const blocked = await evaluate();
  assert.equal(blocked.decision, 'blocked');
  const check = {operation: 'what_if', binding: {...Object.fromEntries(['stream_version', 'tenant_id', 'subscription_id', 'deployment_scope',
    'template_digest', 'parameter_digest'].map(key => [key, plan.content[key]])), plan_digest: plan.plan_digest}};
  const approve = (evaluation, ...expected) => post(actors.approver, `${path}/approvals`, {check, ttl_seconds: 600, evaluation_id: evaluation.id}, ...expected);
  await approve(blocked, 409, 'governance_blocked');
  const violation = blocked.findings.find(({outcome}) => outcome === 'non_compliant');
  const exception = await post(actors.requester, `${ledger}/policy-exceptions`, {plan_id: plan.id, evaluation_id: blocked.id, rule: violation.rule,
    resource: violation.resource, ttl_seconds: 600, justification: 'Synthetic migration client needs shared keys.'});
  await post(actors.reviewer, `${ledger}/policy-exceptions/${exception.id}/decision`, {decision: 'approve', reason: 'Reviewed against the synthetic change record.'}, 200);
  const allowed = await evaluate();
  assert.equal(allowed.decision, 'allowed');
  const approval = await approve(allowed, 201);
  const consumed = await post(actors.operator, `${path}/approvals/${approval.id}/validate`, check, 200);
  assert.equal(consumed.cloud_execution_enabled, false);
  await post(actors.operator, `${path}/approvals/${approval.id}/validate`, check, 409, 'azure_approval_consumed');
  for (const [name, owner, stage] of [['phase5-payments', paymentsTeam, 'production'], ['phase5-reports', ledgerTeam, 'staging']]) {
    await submit(name, {owner, stage});
    await succeeded(name);
    await post(actors.author, `/v1/workloads/${name}/azure-plans`, {stream_version: 1}, 200);
  }
  admin('import-costs', '/phase6/costs.json');
  admin('import-costs', '/phase6/costs.json');
  admin('allocate-costs', period, '/phase6/allocation.json');
  admin('evaluate-budgets', '/phase6/budgets.json');
  show('decisions', 'blocked, then allowed by an approved exception');

  step(10, 'Verify the corresponding operational metrics.');
  for (const [expression, expected] of [
    ['sum(fabric_governance_decisions_total{decision="blocked"})', 1],
    ['sum(fabric_governance_decisions_total{decision="allowed"})', 1],
    ['sum(fabric_governance_operations_total{operation="approval_issue", outcome="blocked"})', 1],
    ['sum(fabric_governance_operations_total{operation="approval_validate", outcome="replayed"})', 1],
    ['sum(fabric_governance_exception_transitions_total{transition="approved"})', 1],
    ['sum(fabric_evidence_failures_total)', 0],
    ['fabric:operations:max{operation="cost_import", outcome="succeeded"}', 1],
    ['fabric:operations:max{operation="cost_import", outcome="replayed"}', 1],
    ['sum(fabric:operations:max{operation="cost_allocation", outcome="reconciliation_failed"})', 0],
  ]) show(expression, await reaches(expression, current => current === expected));
  assert.equal(await value('sum(fabric_api_sli_requests_total{result="bad"})'), 0);
  show('rejections', 'are outcomes and did not count as server failures');
  return {plan, path};
}

async function indicators() {
  step(11, 'Demonstrate the SLI and SLO queries.');
  // Below its minimum, an objective has no ratio. The execution objective needs five terminal outcomes.
  for (let index = 0; index < 6; index += 1) await submit(`demo-slo-${index}`);
  for (let index = 0; index < 6; index += 1) await succeeded(`demo-slo-${index}`);
  for (let index = 0; index < 40; index += 1) await request(actors.author, '/v1/workloads/phase5-ledger');
  for (const slo of ['api_availability', 'api_latency', 'execution_reliability', 'queue_timeliness']) {
    const ratio = await reaches(`1 - slo:error_ratio:1h{slo="${slo}"}`, current => current >= 0 && current <= 1, 120_000);
    const events = await value(`slo:events:increase1h{slo="${slo}"}`);
    const objective = await value(`slo:objective:ratio{slo="${slo}"}`);
    const burn = await value(`slo:burn_rate:1h{slo="${slo}"}`);
    show(slo, `${(ratio * 100).toFixed(2)} percent of about ${events.toFixed(0)} events, objective ${objective * 100} percent, burn rate ${burn.toFixed(2)}`);
  }
  assert.equal(await value('1 - slo:error_ratio:1h{slo="api_availability"}'), 1);
  assert.equal(await value('1 - slo:error_ratio:1h{slo="execution_reliability"}'), 1);
}

async function databaseInterruption() {
  step(12, 'Trigger a controlled database outage.');
  const start = performance.now();
  compose('stop', 'db');
  step(13, 'Observe the readiness and telemetry changes.');
  await request(undefined, '/health/live');
  await request(undefined, '/health/ready', {status: 503, code: 'not_ready'});
  await request(actors.author, '/v1/workloads/phase5-ledger', {status: 500, code: 'internal_error'});
  await reaches('fabric:database_available:min', current => current === 0);
  await reaches('min(fabric_worker_storage_available)', current => current === 0);
  await reaches('sum(fabric_api_readiness_checks_total{outcome!="ready"})', current => current >= 1);
  await reaches('sum(fabric_api_sli_requests_total{result="bad"})', current => current >= 1);
  await until('a stale backlog is still reported', async () => (await prometheus('fabric_execution_outbox_pending')).length === 0);
  for (const alert of ['FabricDatabaseUnavailable', 'FabricWorkerStorageUnavailable']) {
    await firing(alert);
    show('alert', `${alert} firing after ${seconds(performance.now() - start)}`);
  }
  assert.equal((await prometheus('ALERTS{alertname="FabricApiUnavailable", alertstate="firing"}')).length, 0);
  show('backlog gauges', 'withdrawn instead of repeating an old value');
  step(14, 'Restore database availability.');
  compose('up', '--no-build', '--no-deps', '--detach', '--wait', '--wait-timeout', '120', 'db');
  await until('readiness did not recover', async () => (await fetch(`${origin}/health/ready`, {signal: AbortSignal.timeout(3_000)})).status === 200);
  await reaches('fabric:database_available:min', current => current === 1);
  await reaches('fabric:outbox_pending:max', current => current === 0);
  await quiet('FabricDatabaseUnavailable');
  await submit('demo-after-outage');
  await succeeded('demo-after-outage');
  show('recovery', 'readiness, metrics and execution returned, and the alert ended');
}

async function workerInterruption() {
  step(15, 'Interrupt a worker while it holds a lease.');
  compose('exec', '-d', '-e', 'PGAPPNAME=phase6-blocker', ...psql('-c', 'BEGIN; LOCK TABLE workload_desired_state IN ACCESS EXCLUSIVE MODE; SELECT pg_sleep(90);'));
  await until('the fixture did not lock the effect table', () => query(`SELECT EXISTS (SELECT 1 FROM pg_locks l JOIN pg_stat_activity a USING (pid)
    WHERE a.application_name = 'phase6-blocker' AND l.granted AND l.relation = 'workload_desired_state'::regclass)`) === 't');
  const id = newTrace();
  await submit('demo-interrupted', {trace: traceparent(id)});
  await until('the worker did not reach the blocked effect', () => query(`SELECT EXISTS (SELECT 1 FROM pg_locks
    WHERE relation = 'workload_desired_state'::regclass AND NOT granted)`) === 't');
  docker('kill', container('worker'));
  assert.equal(query("SELECT pg_cancel_backend(pid) FROM pg_stat_activity WHERE application_name = 'phase6-blocker'"), 't');
  const receipts = () => query("SELECT count(*) FROM execution_job_status WHERE stream_id = 'demo-interrupted' AND disposition IS NOT NULL");
  assert.equal(receipts(), '0');
  show('worker', 'killed before its transaction committed');
  step(16, 'Verify fenced recovery, one logical effect and the continued trace.');
  compose('up', '--no-build', '--no-deps', '--detach', '--wait', '--wait-timeout', '90', 'worker');
  const recovered = await succeeded('demo-interrupted');
  const {attempts} = (await request(actors.author, `/v1/jobs/${recovered.job_id}/attempts`)).result;
  assert.deepEqual(attempts.map(attempt => [attempt.outcome, attempt.error_class]), [['retry_scheduled', 'lease_expired'], ['succeeded', null]]);
  assert.equal(receipts(), '1');
  show('attempts', 'lease_expired, then succeeded, with one receipt');
  await reaches('sum(fabric_execution_lease_recoveries_total{outcome="retry_scheduled"})', current => current >= 1);
  const spans = await until('the recovered attempt is not in the trace', async () => {
    const found = await trace(id);
    return found.some(span => span.name === 'execution.attempt') && found;
  });
  const enqueue = spans.find(span => span.name === 'outbox.enqueue');
  const attempt = spans.find(span => span.name === 'execution.attempt' && span.attributes.generation === '2');
  assert.equal(attempt?.parent, enqueue.id);
  show('trace', 'attempt 2 in the new worker process continues the original request');
}

async function collectorInterruption() {
  step(17, 'Interrupt the telemetry collector.');
  const before = await value('sum(fabric_events_appended_total)');
  compose('stop', 'otel-collector');
  await firing('FabricTelemetryCollectorUnavailable');
  step(18, 'Verify that application correctness is unaffected.');
  const started = performance.now();
  await submit('demo-without-telemetry');
  await succeeded('demo-without-telemetry');
  await request(undefined, '/health/ready');
  show('workload', `accepted and executed in ${seconds(performance.now() - started)} without a collector`);
  for (const alert of ['FabricApiUnavailable', 'FabricWorkerUnavailable']) {
    assert.equal((await prometheus(`ALERTS{alertname="${alert}", alertstate="firing"}`)).length, 0, 'missing telemetry was reported as an outage');
  }
  await until('the export failure was not logged', () => compose('logs', '--no-color', 'api').includes('telemetry export failed'));
  show('gap', 'reported as unavailable telemetry, not as a service outage');
  compose('up', '--no-build', '--no-deps', '--detach', '--wait', '--wait-timeout', '90', 'otel-collector');
  await reaches('sum(fabric_events_appended_total)', current => current === before + 1, 120_000);
  await quiet('FabricTelemetryCollectorUnavailable');
  show('cumulative counters', 'include the event that happened during the gap');
}

async function recovery({servable}) {
  step(19, 'Create a verified PostgreSQL backup.');
  const server = new Server({project, files, env: options.env});
  const sourceIdentity = server.identity('fabric');
  await assert.rejects(backup(server, {...sourceIdentity, system_identifier: '1'}, folder), RecoveryError);
  const kept = randomUUID();
  await submit('demo-before-backup', {command: kept});
  await succeeded('demo-before-backup');
  const {file, metadata} = await backup(server, sourceIdentity, join(folder, 'backups'));
  await verifyBackup(file);
  show('backup', `${metadata.bytes} bytes, ${Object.keys(metadata.tables).length} tables, sha256 ${metadata.sha256.slice(0, 16)}...`);
  show('consistency point', new Date(metadata.consistency_point_ms).toISOString());
  show('last included event', metadata.last_event.event_id);

  step(20, 'Record a controlled change after the backup.');
  await submit('demo-after-backup-1');
  await succeeded('demo-after-backup-1');
  await submit('demo-after-backup-2');
  await succeeded('demo-after-backup-2');
  const state = await sourceState(server, 'fabric');
  const incident = server.now();
  compose('kill', 'db');
  const loss = dataLoss(metadata, state, incident);
  assert.equal(loss.lost_events, 2);
  show('post-backup events', loss.lost_events);
  show('incident', 'the source database was killed');

  step(21, 'Restore into a separate disposable database.');
  restoreCompose('up', '--no-build', '--detach', '--wait', '--wait-timeout', '120', 'db');
  const target = new Server({project: restoreProject, files: restoreFiles, env: restoreOptions.env});
  const identityOf = {...target.identity('postgres'), database: newRestoreName()};
  assert.notEqual(identityOf.system_identifier, sourceIdentity.system_identifier);
  await assert.rejects(restore(target, file, {...identityOf, database: 'fabric'}), /must be named/);
  await assert.rejects(restore(target, file, {...identityOf, system_identifier: sourceIdentity.system_identifier}), /not the named target/);
  const damaged = join(folder, 'backups', 'damaged.dump');
  copyFileSync(file, damaged);
  appendFileSync(damaged, 'x');
  writeFileSync(`${damaged}.json`, readFileSync(`${file}.json`));
  await assert.rejects(restore(target, damaged, identityOf), RecoveryError);
  assert.ok(!target.exists(identityOf.database));
  show('refused', 'an active name, the wrong server and a damaged file');
  const restored = await restore(target, file, identityOf);
  await assert.rejects(restore(target, file, identityOf), /already exists/);
  show('target', `${identityOf.database} on another server`);

  step(22, 'Verify the restored domain, governance, evidence and FinOps state.');
  const rows = (name) => metadata.tables[name].rows;
  for (const name of ['workload_events', 'workload_command_receipts', 'workload_projection', 'execution_outbox', 'execution_jobs', 'execution_receipts',
    'azure_infrastructure_plans', 'azure_infrastructure_approvals', 'policy_evaluations', 'policy_exceptions', 'audit_evidence',
    'cost_records', 'cost_allocation_lines', 'budget_evaluations']) {
    assert.ok(rows(name) > 0, `the drill needs rows in ${name}`);
  }
  const verified = await verifyRestore(target, restored, adminFor(target, identityOf.database, secrets.restore));
  show('tables identical to the snapshot', verified.tables_compared);
  for (const [name, check] of Object.entries(verified.integrity.checks)) {
    assert.ok(check.records > 0 && check.violations === 0, name);
    show(name, `${check.records} verified`);
  }
  step(23, 'Rebuild and verify the restored projection.');
  assert.equal(verified.integrity.replayed_projection_digest, verified.integrity.stored_projection_digest);
  show('projection', 'two rebuilds from history equal the restored rows');

  writeFileSync(restoreOverride, servable(identityOf.database));
  restoreCompose('up', '--no-build', '--no-deps', '--detach', '--wait', '--wait-timeout', '120', 'api');
  const base = `http://${restoreCompose('port', 'api', '8080')}`;
  await until('the restored service is not ready', async () => (await request(undefined, '/health/ready', {base})).result.status === 'ready');
  const ready = target.now();
  const replayed = await submit('demo-before-backup', {command: kept, base});
  assert.equal(replayed.headers.get('idempotency-replayed'), 'true');
  await request(actors.author, '/v1/workloads/demo-after-backup-1', {status: 404, code: 'workload_not_found', base});
  const {result: evidence} = await request(actors.auditor, '/v1/audit/evidence', {base});
  assert.ok(evidence.items.length > 0);
  show('restored service', 'replays the included command and lacks the later workloads');

  step(24, 'Report the observed recovery point and duration, and record the evidence.');
  compose('up', '--no-build', '--no-deps', '--detach', '--wait', '--wait-timeout', '120', 'db');
  await until('the source did not recover', async () => (await fetch(`${origin}/health/ready`, {signal: AbortSignal.timeout(3_000)})).status === 200);
  const completed_at_ms = server.now();
  const reports = [
    report('backup_verification', metadata, {completed_at_ms}),
    report('restore_verification', metadata, {restored: verified, ready_at_ms: ready, completed_at_ms}),
    report('recovery_drill', metadata, {restored: verified, ready_at_ms: ready, loss, completed_at_ms}),
  ];
  const record = (value) => {
    const local = join(folder, 'report.json');
    writeFileSync(local, JSON.stringify(value));
    chmodSync(local, 0o644);
    compose('cp', local, 'api:/tmp/report.json');
    return JSON.parse(admin('record-recovery', '/tmp/report.json'));
  };
  for (const value of reports) {
    const recorded = record(value);
    show('evidence', `${recorded.kind} (${recorded.source_class})`);
  }
  // Recording the same report again adds nothing.
  record(reports[2]);
  assert.throws(() => record({...reports[2], completed_at_ms: completed_at_ms + 1}));
  assert.throws(() => record({...reports[2], report_id: randomUUID(), data_loss: {...loss, lost_interval_ms: null}}));
  const {entries} = verifyEvidence(admin('export-evidence', '--all'));
  assert.equal(entries.filter(({evidence: item}) => item.kind === 'recovery_drill').length, 1);
  const {result: controls} = await request(actors.auditor, '/v1/audit/controls');
  const control = (reference) => controls.controls.find(item => item.reference === reference);
  assert.equal(control('A.8.13').evidence_availability, 'available');
  assert.equal(control('A.8.13').implementation_status, 'partial');
  show('observed recovery point', `${loss.lost_events} events, ${seconds(loss.lost_interval_ms)} after the consistency point`);
  show('restore duration', seconds(verified.restored_at_ms - verified.started_at_ms));
  show('restore and verification', seconds(verified.verified_at_ms - verified.started_at_ms));
  show('incident to service readiness', seconds(ready - incident));
  show('scope', 'one local drill with synthetic data, not a guaranteed objective');
  assert.equal(JSON.parse(admin('verify-integrity')).verified, true);
  dropRestore(target, identityOf);
  assert.ok(!target.exists(identityOf.database));
  await reaches('fabric:operations:max{operation="recovery_record", outcome="succeeded"}', current => current >= 3);
}

async function finalChecks({path}, boards) {
  step(25, 'Confirm that cloud execution remains disabled and nothing private was exported.');
  await post(actors.operator, `${path}/apply`, {}, 404);
  for (const service of ['api', 'worker']) {
    const names = JSON.parse(docker('inspect', '--format', '{{json .Config.Env}}', container(service))).map(entry => entry.split('=')[0]);
    assert.ok(!names.some(name => /^(ARM_|OTEL_|AZURE_(CLIENT|TENANT|SUBSCRIPTION|FEDERATED))/.test(name)), service);
  }
  // Every stored series uses listed names and labels, and no label carries a runtime value.
  const inventory = JSON.parse(source('infra', 'observability', 'metrics.json'));
  const listed = Object.values(inventory.instruments);
  const stored = await prometheus('{job=~"azure-platform-fabric/.+"}');
  assert.ok(stored.length > 100);
  const observed = new Set();
  for (const {metric} of stored) {
    const item = listed.find(candidate => metric.__name__ === candidate.prometheus || (candidate.type === 'histogram'
      && ['_bucket', '_count', '_sum'].some(suffix => metric.__name__ === candidate.prometheus + suffix)));
    assert.ok(item, `${metric.__name__} is not in the inventory`);
    observed.add(item.prometheus);
    const allowed = Object.fromEntries(Object.entries(item.labels).map(([name, values]) => [name.replaceAll('.', '_'), values]));
    for (const [label, text] of Object.entries(metric)) {
      if (['__name__', 'job', 'instance', 'le'].includes(label)) continue;
      assert.ok(allowed[label]?.includes(text), `${metric.__name__} has an unlisted ${label}`);
    }
  }
  const missing = listed.map(item => item.prometheus).filter(name => !observed.has(name));
  assert.deepEqual(missing, [], 'inventory entries that were never exported');
  show('series', `${stored.length} stored, all ${observed.size} inventory metrics observed`);
  let answered = 0;
  let total = 0;
  for (const board of Object.values(boards)) {
    for (const {targets: queries} of board.panels.filter(panel => panel.targets)) {
      for (const {expr} of queries) {
        total += 1;
        if ((await prometheus(expr.replaceAll('$__range', '30m'))).length) answered += 1;
      }
    }
  }
  assert.ok(answered / total > 0.7, `${answered} of ${total}`);
  show('dashboard queries', `${total} accepted by Prometheus, ${answered} returned data`);
  const logs = compose('logs', '--no-color');
  for (const secret of [...Object.values(secrets), 'private-state', 'private-baggage', bearer(actors.author).slice(7, 40), 'PRIVATE KEY']) {
    assert.ok(!logs.includes(secret), 'a log contains private data');
  }
  // The coverage has a point at every fifth minute of the clock, so a new stack has none at first.
  const coverage = await reaches('max(slo:window_coverage:30d)', current => current > 0, 360_000);
  assert.ok(coverage < 0.01);
  show('observed share of 30 days', `${(coverage * 100).toFixed(3)} percent, so no 30 day claim is made`);
  show('cloud execution', 'no apply route, provider client or Azure credential');
  show('logs, spans and labels', 'no credential, token, baggage or identity');
}

let started = false;
try {
  const prepared = prepare();
  started = true;
  compose('build', '--build-arg', `CARGO_BUILD_JOBS=${process.env.CARGO_BUILD_JOBS ?? '1'}`);
  compose('up', '--no-build', '--detach', '--wait', '--wait-timeout', '240');
  connect();
  const boards = await environmentChecks();
  await traceAndMetrics();
  const governed = await governance(prepared.period);
  await indicators();
  await databaseInterruption();
  await workerInterruption();
  await collectorInterruption();
  await recovery(prepared);
  await finalChecks(governed, boards);
} catch (error) {
  // A failure leaves this much context before the disposable environment is removed.
  if (started) for (const service of ['otel-collector', 'tempo', 'prometheus', 'grafana', 'api', 'worker']) {
    try { console.error(`--- ${service}\n${compose('logs', '--no-color', '--tail', '15', service)}`); } catch { /* not started */ }
  }
  throw error;
} finally {
  try {
    if (started) {
      step(26, 'Clean up the task-owned resources.');
      restoreCompose('down', '--volumes', '--remove-orphans');
      compose('down', '--volumes', '--remove-orphans', '--rmi', 'local');
      for (const [kind, ...args] of [['container', 'ps', '--all'], ['volume', 'volume', 'ls'], ['network', 'network', 'ls']]) {
        const left = docker(...args, '--quiet', '--filter', `name=${project}`);
        assert.equal(left, '', `a ${kind} of this run remains`);
      }
      show('removed', 'containers, volumes, networks and images of this run');
    }
  } finally {
    rmSync(folder, {recursive: true, force: true});
  }
}
console.log('\nPhase 6 demonstration passed. All measurements are local observations.');
