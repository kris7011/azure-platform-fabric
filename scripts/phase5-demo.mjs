import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import { generateKeyPairSync, randomBytes, randomUUID, sign } from 'node:crypto';
import { chmodSync, mkdirSync, mkdtempSync, readFileSync, readdirSync, rmdirSync, unlinkSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { setTimeout as sleep } from 'node:timers/promises';
import { fileURLToPath } from 'node:url';
import { sha256 } from './bicep-toolchain.mjs';
import { verifyEvidence } from './verify-evidence.mjs';

const root = fileURLToPath(new URL('..', import.meta.url));
const folder = mkdtempSync(join(tmpdir(), 'fabric-phase5-'));
const templates = join(folder, 'bicep');
const mount = join(folder, 'mount');
const override = join(folder, 'compose.json');
const project = `fabric-phase5-${randomBytes(6).toString('hex')}`;
const source = (...parts) => readFileSync(join(root, ...parts), 'utf8');
const targets = JSON.parse(source('infra', 'azure', 'targets.example.json'));
const tenant = targets.tenant_id;
const [audience, client] = [randomUUID(), randomUUID()];
const [ledgerTeam, paymentsTeam] = ['demo-ledger-team', 'demo-payments-team'];
const identity = (permissions, ...teams) => ({object_id: randomUUID(), permissions, teams});
const actors = {
  author: identity(['reader', 'contributor', 'planner'], ledgerTeam, paymentsTeam),
  evaluator: identity(['policy_evaluator', 'governance_reader'], ledgerTeam, paymentsTeam),
  requester: identity(['exception_requester', 'exception_approver'], ledgerTeam),
  reviewer: identity(['exception_approver', 'governance_reader'], ledgerTeam),
  approver: identity(['reader', 'approver'], ledgerTeam),
  operator: identity(['reader', 'operator'], ledgerTeam),
  ledgerCosts: identity(['cost_reader'], ledgerTeam),
  paymentsCosts: identity(['cost_reader'], paymentsTeam),
  auditor: identity(['auditor']),
};
const {publicKey, privateKey} = generateKeyPairSync('rsa', {modulusLength: 2048});
const options = {cwd: root, encoding: 'utf8', maxBuffer: 16 * 1024 * 1024, env: {...process.env,
  POSTGRES_PASSWORD: randomBytes(24).toString('hex'), API_PORT: '0', COMPOSE_PARALLEL_LIMIT: '1',
}};
const compose = (...args) => execFileSync('docker', ['compose', '--project-name', project,
  '-f', join(root, 'compose.yaml'), '-f', override, '--profile', 'worker', ...args], options).trim();
const admin = (...args) => compose('exec', '-T', 'api', '/usr/local/bin/platform-api', ...args);
const step = (number, text) => console.log(`\n[${String(number).padStart(2)}] ${text}`);
const show = (label, value) => console.log(`     ${label}: ${value}`);
let origin;

function bearer(subject) {
  const now = Math.floor(Date.now() / 1000);
  const fields = {ver: '2.0', tid: tenant, iss: `https://login.microsoftonline.com/${tenant}/v2.0`,
    aud: audience, azp: client, sub: subject.object_id, oid: subject.object_id,
    exp: now + 300, nbf: now - 10, scp: 'Fabric.Access'};
  const encode = (value) => Buffer.from(JSON.stringify(value)).toString('base64url');
  const input = `${encode({alg: 'RS256', kid: 'phase5-demo'})}.${encode(fields)}`;
  return `Bearer ${input}.${sign('RSA-SHA256', Buffer.from(input), privateKey).toString('base64url')}`;
}

async function request(actor, path, {method = 'GET', body, headers = {}, status = 200, code} = {}) {
  if (actor) headers.Authorization = bearer(actor);
  if (body && typeof body !== 'string') {
    headers['Content-Type'] = 'application/json';
    body = JSON.stringify(body);
  }
  const response = await fetch(`${origin}${path}`, {method, headers, body, signal: AbortSignal.timeout(15_000)});
  const result = await response.json();
  assert.equal(response.status, status, `${method} ${path} ${result.error?.code ?? ''}`);
  if (code) assert.equal(result.error.code, code);
  return result;
}
const post = (actor, path, body, status = 201, code) => request(actor, path, {method: 'POST', body, status, code});

// The usage month must contain the events this run creates.
const now = new Date();
const month = (offset) => new Date(Date.UTC(now.getUTCFullYear(), now.getUTCMonth() + offset, 1)).toISOString().slice(0, 7);
const period = month(0);
const rebase = (text) => text.replaceAll('2026-12-01', `${month(1)}-01`).replaceAll('2026-11', period);

function prepare() {
  mkdirSync(mount);
  const {n, e} = publicKey.export({format: 'jwk'});
  const compiled = readFileSync(join(templates, 'workload.json'));
  // Test-only seam: an operator-owned artifact file. No HTTP route can change or inject a template.
  const violating = JSON.parse(compiled);
  violating.resources.storage.properties.template.resources[0].properties.allowSharedKeyAccess = true;
  const files = {
    'identity.json': JSON.stringify({tenant_id: tenant, audience, allowed_clients: [client],
      keys: [{kid: 'phase5-demo', kty: 'RSA', alg: 'RS256', n, e}], principals: Object.values(actors)}),
    'targets.json': JSON.stringify(targets),
    'workload.json': compiled,
    'violating.json': JSON.stringify(violating),
    'policy.json': source('infra', 'azure', 'governance', 'policy-bundle.json'),
    'costs.json': rebase(source('examples', 'finops', 'synthetic-costs.v1.json')),
    'allocation.json': source('examples', 'finops', 'allocation-policy.v1.json'),
    'budgets.json': rebase(source('examples', 'finops', 'budgets.v1.json')),
  };
  const conflicting = JSON.parse(files['costs.json']);
  conflicting.records[0].amount = '1';
  files['conflict.json'] = JSON.stringify(conflicting);
  chmodSync(mount, 0o755);
  for (const [name, content] of Object.entries(files)) {
    writeFileSync(join(mount, name), content);
    chmodSync(join(mount, name), 0o644);
  }
  configure('workload.json');
}

function configure(template) {
  writeFileSync(override, JSON.stringify({services: {api: {
    environment: {API_AUTH_MODE: 'entra', API_AUTH_CONFIG: '/phase5/identity.json',
      AZURE_PLAN_TARGETS: '/phase5/targets.json', AZURE_PLAN_TEMPLATE: `/phase5/${template}`,
      GOVERNANCE_MODE: 'enforced', GOVERNANCE_POLICY: '/phase5/policy.json'},
    volumes: [{type: 'bind', source: mount, target: '/phase5', read_only: true, bind: {create_host_path: false}}],
  }}}));
}

function serve(template) {
  configure(template);
  compose('up', '--no-build', '--no-deps', '--detach', '--wait', '--wait-timeout', '90', 'api');
  connect();
}

function connect() {
  const address = compose('port', 'api', '8080');
  assert.match(address, /^127\.0\.0\.1:\d+$/);
  origin = `http://${address}`;
}

async function submit(name, owner, environment) {
  const body = `apiVersion: platform.fabric/v1\nkind: Workload\nmetadata: {name: ${name}, owner: ${owner}}\nspec: {environment: ${environment}}\n`;
  await request(actors.author, '/v1/workload-manifests', {method: 'POST', body, status: 201,
    headers: {'Content-Type': 'application/yaml', 'X-Command-Id': randomUUID()}});
  const deadline = Date.now() + 30_000;
  let execution;
  do {
    execution = await request(actors.author, `/v1/workloads/${name}/execution`);
    if (execution.state !== 'succeeded') await sleep(150);
  } while (execution.state !== 'succeeded' && Date.now() < deadline);
  assert.equal(execution.state, 'succeeded');
  return execution;
}

const ledger = '/v1/workloads/phase5-ledger';
const createPlan = (name) => post(actors.author, `/v1/workloads/${name}/azure-plans`, {stream_version: 1}, 200);
const planPath = (plan) => `${ledger}/azure-plans/${plan.id}`;
const evaluate = (plan) => post(actors.evaluator, `${planPath(plan)}/policy-evaluations`, {});
const check = (plan) => ({operation: 'what_if', binding: {
  ...Object.fromEntries(['stream_version', 'tenant_id', 'subscription_id', 'deployment_scope',
    'template_digest', 'parameter_digest'].map((key) => [key, plan.content[key]])),
  plan_digest: plan.plan_digest,
}});
const approve = (plan, evaluation, status, code) => post(actors.approver, `${planPath(plan)}/approvals`,
  {check: check(plan), ttl_seconds: 300, ...(evaluation && {evaluation_id: evaluation.id})}, status, code);
const consume = (plan, approval, status = 200, code) =>
  post(actors.operator, `${planPath(plan)}/approvals/${approval.id}/validate`, check(plan), status, code);
const violated = (evaluation) => evaluation.findings.filter(({outcome}) => outcome === 'non_compliant');
const decide = (actor, id, decision, status = 200, code) => post(actor, `${ledger}/policy-exceptions/${id}/decision`,
  {decision, reason: 'Reviewed against the synthetic change record.'}, status, code);

async function governance() {
  step(1, 'Submit declarative workload intent.');
  const execution = await submit('phase5-ledger', ledgerTeam, 'development');
  step(2, 'Wait for the durable local execution receipt.');
  show('receipt job', execution.job_id);

  step(3, 'Generate an offline Azure plan (contract v2 with a derived cost allocation identifier).');
  const plan = await createPlan('phase5-ledger');
  assert.equal(plan.content.contract, 'platform.fabric/azure-plan/v2');
  assert.equal(plan.content.cost_allocation, `${ledgerTeam}--phase5-ledger`);
  assert.equal(sha256(readFileSync(join(templates, 'workload.json'))), plan.content.template_digest);
  show('plan', plan.id);

  step(4, 'Evaluate the plan against the activated policy bundle.');
  await request(undefined, `${planPath(plan)}/policy-evaluations`, {method: 'POST', body: {}, status: 401});
  await post(actors.author, `${planPath(plan)}/policy-evaluations`, {}, 403);
  const evaluation = await evaluate(plan);
  show('policy digest', evaluation.policy_digest);

  step(5, 'Inspect the compliant evaluation.');
  const stored = await request(actors.evaluator, `${ledger}/policy-evaluations/${evaluation.id}`);
  assert.deepEqual(stored, evaluation);
  assert.equal(evaluation.decision, 'allowed');
  assert.equal(evaluation.provenance, 'offline_evaluation');
  const outcomes = Object.groupBy(evaluation.findings, ({outcome}) => outcome);
  show('outcomes', Object.entries(outcomes).map(([name, {length}]) => `${name}=${length}`).join(' '));

  step(6, 'Evaluate a deliberately noncompliant artifact mounted by the operator.');
  serve('violating.json');
  const bad = await createPlan('phase5-ledger');
  assert.notEqual(bad.id, plan.id);
  const blocked = await evaluate(bad);
  const [violation] = violated(blocked);
  show('violation', `${violation.rule} on ${violation.resource_type}`);

  step(7, 'A blocking violation prevents approval.');
  assert.equal(blocked.decision, 'blocked');
  await approve(bad, blocked, 409, 'governance_blocked');
  await approve(bad, undefined, 409, 'governance_required');
  show('approval', 'refused');

  step(8, 'Request and independently approve an exactly scoped local exception.');
  const body = {plan_id: bad.id, evaluation_id: blocked.id, rule: violation.rule, resource: violation.resource,
    justification: 'Synthetic migration client needs shared keys.', ttl_seconds: 120};
  const exceptions = `${ledger}/policy-exceptions`;
  const exception = await post(actors.requester, exceptions, body);
  await decide(actors.requester, exception.id, 'approve', 403);
  const active = await decide(actors.reviewer, exception.id, 'approve');
  assert.equal(active.status, 'active');
  const exempt = await evaluate(bad);
  assert.equal(exempt.decision, 'allowed');
  assert.equal(exempt.findings.find(({exception_id}) => exception_id)?.outcome, 'exempt');
  show('exception', `${exception.id} active, self-approval refused`);

  step(9, 'Reject mismatched, protected, revoked and expired exceptions.');
  await post(actors.requester, exceptions, {...body, resource: '*'}, 409, 'azure_binding_mismatch');
  await post(actors.requester, exceptions, {...body, rule: 'require-owner-tag'}, 409, 'policy_rule_not_exemptable');
  const revocable = await approve(bad, exempt, 201);
  await decide(actors.reviewer, exception.id, 'revoke');
  await consume(bad, revocable, 409, 'policy_exception_inactive');
  const short = await post(actors.requester, exceptions, {...body, ttl_seconds: 60});
  await decide(actors.reviewer, short.id, 'approve');
  const expiring = await approve(bad, await evaluate(bad), 201);
  const expiryDeadline = performance.now() + 75_000;
  let status;
  do {
    ({status} = await request(actors.reviewer, `${exceptions}/${short.id}`));
    if (status === 'expired') break;
    assert.equal(status, 'active');
    await sleep(1_000);
  } while (performance.now() < expiryDeadline);
  assert.equal(status, 'expired');
  await consume(bad, expiring, 409, 'policy_exception_inactive');
  show('consumption', 'refused after revocation and after expiry');

  step(10, 'Verify the governance-aware approval gate with the compliant artifact.');
  serve('workload.json');
  const current = await evaluate(plan);
  assert.equal(current.artifact_findings_digest, evaluation.artifact_findings_digest);
  const approval = await approve(plan, current, 201);
  assert.equal(approval.governance.evaluation_id, current.id);
  const result = await consume(plan, approval);
  assert.equal(result.cloud_execution_enabled, false);
  await consume(plan, approval, 409, 'azure_approval_consumed');
  show('approval', `${approval.id} consumed once, replay refused`);
  return plan;
}

async function finops() {
  await submit('phase5-payments', paymentsTeam, 'production');
  await submit('phase5-reports', ledgerTeam, 'staging');
  for (const name of ['phase5-payments', 'phase5-reports']) await createPlan(name);

  step(11, 'Import synthetic cost records through the local administrative command.');
  const first = JSON.parse(admin('import-costs', '/phase5/costs.json'));
  assert.equal(first.inserted, first.records);
  show('records', `${first.inserted} inserted from ${first.dataset_id}`);

  step(12, 'Repeat the import without double counting and reject conflicting content.');
  const repeated = JSON.parse(admin('import-costs', '/phase5/costs.json'));
  assert.ok(repeated.replayed && repeated.inserted === 0);
  assert.throws(() => admin('import-costs', '/phase5/conflict.json'));
  show('repeat', 'replayed, 0 inserted');

  step(13, 'Allocate direct and shared costs exactly.');
  const runs = JSON.parse(admin('allocate-costs', period, '/phase5/allocation.json'));
  const micros = (text) => BigInt(text.replace('.', ''));
  for (const run of runs) {
    assert.equal(micros(run.allocated_total) + micros(run.unallocated_total), micros(run.source_total));
    show(`${run.currency} ${run.basis}`,
      `source ${run.source_total} = allocated ${run.allocated_total} + unallocated ${run.unallocated_total}`);
  }
  assert.ok(JSON.parse(admin('allocate-costs', period, '/phase5/allocation.json')).every(({replayed}) => replayed));

  step(14, 'Inspect workload and team cost reports.');
  const costs = (actor, scope, status, code) => request(actor, `/v1/${scope}/costs?billing_period=${period}`, {status, code});
  const workload = await costs(actors.ledgerCosts, 'workloads/phase5-ledger');
  for (const item of workload.items) show(`phase5-ledger ${item.kind}`, `${item.amount} ${item.currency} (${item.basis}, ${item.source_class})`);
  const team = await costs(actors.ledgerCosts, `teams/${ledgerTeam}`);
  assert.ok(team.items.every((item) => item.team === ledgerTeam));
  await costs(actors.paymentsCosts, `teams/${ledgerTeam}`, 403, 'forbidden');
  await costs(actors.paymentsCosts, 'audit', 403, 'forbidden');
  show('cross-team access', 'refused');

  step(15, 'Evaluate budget thresholds. A reached threshold stops nothing.');
  const budgets = JSON.parse(admin('evaluate-budgets', '/phase5/budgets.json'));
  for (const item of budgets) {
    show(item.budget_id, `${item.allocated_cost} of ${item.amount} ${item.currency}, ${item.state}`);
  }
  assert.equal(budgets.find(({budget_id: id}) => id === 'payments-team-monthly').state, 'budget_reached');
  const page = await request(actors.paymentsCosts, `/v1/teams/${paymentsTeam}/budgets`);
  assert.equal(page.items[0].evaluation.reached_threshold, 100);
}

async function evidence(plan) {
  step(16, 'Export traceable audit evidence and verify every digest independently.');
  const exported = admin('export-evidence', 'phase5-ledger');
  const {header, entries} = verifyEvidence(exported);
  assert.equal(admin('export-evidence', 'phase5-ledger', String(header.through_sequence)), exported);
  const kinds = Object.groupBy(entries, ({evidence}) => evidence.kind);
  for (const kind of ['workload_event', 'execution_receipt', 'infrastructure_plan', 'policy_evaluation',
    'exception_requested', 'exception_reviewed', 'exception_revoked', 'approval_issued', 'approval_consumed',
    'cost_allocation', 'budget_evaluation']) {
    assert.ok(kinds[kind]?.length, `missing ${kind}`);
    show(kind, `${kinds[kind].length} (${kinds[kind][0].evidence.source_class})`);
  }
  assert.throws(() => verifyEvidence(exported.replace(ledgerTeam, paymentsTeam)));
  const entry = kinds.infrastructure_plan.find(({evidence}) => evidence.source_id === plan.id).evidence;
  assert.equal(JSON.parse(entry.content).receipt_job_id, plan.content.receipt_job_id);
  await request(actors.paymentsCosts, `${ledger}/evidence`, {status: 403, code: 'forbidden'});

  step(17, 'Inspect the candidate ISO/IEC 27001 control-to-evidence mapping.');
  const report = await request(actors.auditor, '/v1/audit/controls');
  const availability = Object.groupBy(report.controls, (control) => control.evidence_availability);
  show('controls', Object.entries(availability).map(([name, {length}]) => `${name}=${length}`).join(' '));
  show('statement', report.statement);
  assert.ok(report.controls.every(({known_gaps: gaps}) => gaps.length > 0));
  await request(actors.evaluator, '/v1/audit/controls', {status: 403, code: 'forbidden'});

  step(18, 'Confirm that cloud execution is disabled.');
  await post(actors.operator, `${planPath(plan)}/apply`, {}, 404);
  for (const service of ['api', 'worker']) {
    const names = Object.keys(JSON.parse(execFileSync('docker', ['inspect', '--format',
      '{{json .Config.Env}}', compose('ps', '--quiet', service)], options)).reduce((all, entry) => ({
      ...all, [entry.split('=')[0]]: true}), {}));
    assert.ok(!names.some((name) => /^(ARM_|AZURE_(CLIENT|TENANT|SUBSCRIPTION|FEDERATED))/.test(name)), service);
  }
  show('cloud execution', 'no apply route, provider client or Azure credential in either container');
}

// All paths below this root belong to the current run.
function cleanDirectory(directory) {
  for (const entry of readdirSync(directory, {withFileTypes: true})) {
    const child = join(directory, entry.name);
    if (entry.isDirectory()) cleanDirectory(child);
    else unlinkSync(child);
  }
  rmdirSync(directory);
}

let started = false;
try {
  execFileSync(process.execPath, [join(root, 'scripts', 'validate-bicep.mjs'), templates], {cwd: root, stdio: 'inherit'});
  prepare();
  started = true;
  compose('build', '--build-arg', `CARGO_BUILD_JOBS=${process.env.CARGO_BUILD_JOBS ?? '1'}`);
  compose('up', '--no-build', '--detach', '--wait', '--wait-timeout', '120');
  connect();
  const plan = await governance();
  await finops();
  await evidence(plan);
  console.log('\nPhase 5 demonstration passed. All results are local, offline or synthetic.');
} finally {
  try {
    if (started) compose('down', '--volumes', '--rmi', 'local');
  } finally {
    cleanDirectory(folder);
  }
}
