import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import { generateKeyPairSync, randomBytes, randomUUID, sign } from 'node:crypto';
import { mkdtempSync, readFileSync, unlinkSync, writeFileSync, readdirSync, rmdirSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { setTimeout as sleep } from 'node:timers/promises';
import { fileURLToPath } from 'node:url';
import { sha256 } from './bicep-toolchain.mjs';

const root = fileURLToPath(new URL('..', import.meta.url));
const folder = mkdtempSync(join(tmpdir(), 'fabric-phase4-'));
const templateDir = join(folder, 'bicep');
const template = join(templateDir, 'workload.json');
const authFile = join(folder, 'identity.json');
const override = join(folder, 'compose.json');
const targets = join(root, 'infra', 'azure', 'targets.example.json');
const project = `fabric-phase4-${randomBytes(6).toString('hex')}`;
const team = 'demo-planning-team';
const tenant = JSON.parse(readFileSync(targets, 'utf8')).tenant_id;
const audience = randomUUID();
const client = randomUUID();
const principals = [
  {object_id: randomUUID(), permissions: ['reader', 'contributor', 'planner'], teams: [team]},
  {object_id: randomUUID(), permissions: ['reader', 'approver'], teams: [team]},
  {object_id: randomUUID(), permissions: ['reader', 'operator'], teams: [team]},
  {object_id: randomUUID(), permissions: ['reader'], teams: ['different-team']},
];
const [planner, approver, operator, outsider] = principals;
const {publicKey, privateKey} = generateKeyPairSync('rsa', {modulusLength: 2048});
const options = {cwd: root, encoding: 'utf8', env: {...process.env,
  POSTGRES_PASSWORD: randomBytes(24).toString('hex'), API_PORT: '0', COMPOSE_PARALLEL_LIMIT: '1',
}};
const compose = (...args) => execFileSync('docker', ['compose', '--project-name', project,
  '-f', join(root, 'compose.yaml'), '-f', override, '--profile', 'worker', ...args], options).trim();

function bearer(subject) {
  const now = Math.floor(Date.now() / 1000);
  const fields = {ver: '2.0', tid: tenant, iss: `https://login.microsoftonline.com/${tenant}/v2.0`,
    aud: audience, azp: client, sub: subject.object_id, oid: subject.object_id,
    exp: now + 300, nbf: now - 10, scp: 'Fabric.Access'};
  const encode = (value) => Buffer.from(JSON.stringify(value)).toString('base64url');
  const input = `${encode({alg: 'RS256', kid: 'phase4-demo'})}.${encode(fields)}`;
  return `Bearer ${input}.${sign('RSA-SHA256', Buffer.from(input), privateKey).toString('base64url')}`;
}

function prepare() {
  const {n, e} = publicKey.export({format: 'jwk'});
  writeFileSync(authFile, JSON.stringify({
    tenant_id: tenant, audience, allowed_clients: [client],
    keys: [{kid: 'phase4-demo', kty: 'RSA', alg: 'RS256', n, e}], principals,
  }));
  const mounts = [[authFile, '/phase4/identity.json'], [targets, '/phase4/targets.json'], [template, '/phase4/workload.json']];
  writeFileSync(override, JSON.stringify({services: {api: {
    environment: {API_AUTH_MODE: 'entra', API_AUTH_CONFIG: mounts[0][1], GOVERNANCE_MODE: 'legacy-ungoverned',
      AZURE_PLAN_TARGETS: mounts[1][1], AZURE_PLAN_TEMPLATE: mounts[2][1]},
    volumes: mounts.map(([source, target]) => ({type: 'bind', source, target, read_only: true,
      bind: {create_host_path: false}})),
  }}}));
}

async function demonstrate(origin) {
  async function request(actor, path, {method = 'GET', body, headers = {}, status = 200} = {}) {
    if (actor) headers.Authorization = bearer(actor);
    if (body && typeof body !== 'string') {
      headers['Content-Type'] = 'application/json';
      body = JSON.stringify(body);
    }
    const response = await fetch(`${origin}${path}`, {method, headers, body, signal: AbortSignal.timeout(10_000)});
    const result = await response.json();
    assert.equal(response.status, status, `${path} ${result.error?.code ?? ''}`);
    if (result.error) assert.equal(result.error.correlation_id, response.headers.get('x-correlation-id'));
    return result;
  }

  const workload = 'phase4-demo-ledger';
  const path = `/v1/workloads/${workload}`;
  const manifest = `apiVersion: platform.fabric/v1\nkind: Workload\nmetadata: {name: ${workload}, owner: ${team}}\nspec: {environment: staging}\n`;
  const commandHeaders = () => ({'Content-Type': 'application/yaml', 'X-Command-Id': randomUUID()});
  await request(planner, '/v1/workload-manifests', {method: 'POST', body: manifest, headers: commandHeaders(), status: 201});

  let execution;
  const deadline = Date.now() + 30_000;
  do {
    execution = await request(planner, `${path}/execution`);
    if (execution.state !== 'succeeded') await sleep(150);
  } while (execution.state !== 'succeeded' && Date.now() < deadline);
  assert.equal(execution.state, 'succeeded');
  console.log('Submitted staging workload and verified its durable local execution receipt.');

  const plans = `${path}/azure-plans`;
  await request(undefined, plans, {method: 'POST', body: {stream_version: 1}, status: 401});
  await request(outsider, plans, {method: 'POST', body: {stream_version: 1}, headers: {'X-Role': 'planner'}, status: 403});
  const plan = await request(planner, plans, {method: 'POST', body: {stream_version: 1}});
  assert.equal(plan.content.receipt_job_id, execution.job_id);
  assert.equal(plan.content.environment, 'sandbox');
  const planPath = `${plans}/${plan.id}`;
  assert.deepEqual(await request(approver, planPath), plan);
  const compiled = readFileSync(template);
  const parameters = Buffer.from(plan.parameters_json, 'utf8');
  assert.equal(JSON.parse(parameters).parameters.environment.value, 'sandbox');
  assert.equal(sha256(compiled), plan.content.template_digest);
  assert.equal(sha256(parameters), plan.content.parameter_digest);
  console.log(`Anonymous and spoofed requests rejected. Reviewed offline plan ${plan.id}.`);
  console.log(`Template SHA-256 ${plan.content.template_digest}\nParameters SHA-256 ${plan.content.parameter_digest}`);

  const check = {operation: 'what_if', binding: {
    ...Object.fromEntries(['stream_version', 'tenant_id', 'subscription_id', 'deployment_scope',
      'template_digest', 'parameter_digest'].map((key) => [key, plan.content[key]])),
    plan_digest: plan.plan_digest,
  }};
  const approvals = `${planPath}/approvals`;
  const approve = (check) => request(approver, approvals, {method: 'POST', body: {check, ttl_seconds: 120}, status: 201});
  const approval = await approve(check);
  const approvalPath = `${approvals}/${approval.id}`;
  assert.equal(approval.approved_by.object_id, approver.object_id);
  assert.equal((await request(planner, approvalPath)).consumed_at_ms, null);
  const validate = (path, body, status) => request(operator, `${path}/validate`, {method: 'POST', body, status});
  const changed = Buffer.concat([parameters, Buffer.from('\n')]);
  const rejected = await validate(approvalPath, {...check, binding: {...check.binding, parameter_digest: sha256(changed)}}, 409);
  assert.equal(rejected.error.code, 'azure_binding_mismatch');
  assert.equal((await validate(approvalPath, {...check, operation: 'apply'}, 409)).error.code, 'azure_wrong_operation');
  const result = await validate(approvalPath, check, 200);
  assert.equal(result.status, 'validated_offline');
  assert.equal(result.cloud_execution_enabled, false);
  assert.equal((await validate(approvalPath, check, 409)).error.code, 'azure_approval_consumed');

  const applyCheck = {...check, operation: 'apply'};
  const applyApproval = await approve(applyCheck);
  await request(planner, `${path}/manifest`, {method: 'PUT', body: manifest,
    headers: {...commandHeaders(), 'X-Expected-Stream-Version': '1'}});
  assert.equal((await validate(`${approvals}/${applyApproval.id}`, applyCheck, 409)).error.code, 'stale_stream_version');
  await request(operator, `${planPath}/apply`, {method: 'POST', body: {}, status: 404});
  console.log('Independent approval validated locally once. Changed bytes, wrong operation, replay and stale revision rejected.');
  console.log('Cloud execution disabled.');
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
  execFileSync(process.execPath, [join(root, 'scripts', 'validate-bicep.mjs'), templateDir], {cwd: root, stdio: 'inherit'});
  prepare();
  started = true;
  compose('build', '--build-arg', `CARGO_BUILD_JOBS=${process.env.CARGO_BUILD_JOBS ?? '1'}`);
  compose('up', '--no-build', '--detach', '--wait', '--wait-timeout', '120');
  const address = compose('port', 'api', '8080');
  assert.match(address, /^127\.0\.0\.1:\d+$/);
  await demonstrate(`http://${address}`);
} finally {
  try {
    if (started) compose('down', '--volumes', '--rmi', 'local');
  } finally {
    cleanDirectory(folder);
  }
}
