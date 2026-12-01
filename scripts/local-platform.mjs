// Starts isolated platform instances for tests and demonstrations: one disposable PostgreSQL container and
// native processes. Everything belongs to one run, carries its ID and is removed by close().
import assert from 'node:assert/strict';
import { execFileSync, spawn } from 'node:child_process';
import { generateKeyPairSync, randomBytes, randomUUID, sign } from 'node:crypto';
import { existsSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { createServer } from 'node:net';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { setTimeout as sleep } from 'node:timers/promises';
import { fileURLToPath } from 'node:url';

export const root = fileURLToPath(new URL('..', import.meta.url));
const IMAGE = 'postgres:17-bookworm';
const suffix = process.platform === 'win32' ? '.exe' : '';

export async function until(check, description, timeout = 30_000, every = 150) {
  const deadline = Date.now() + timeout;
  for (;;) {
    const result = await check();
    if (result) return result;
    if (Date.now() > deadline) assert.fail(description);
    await sleep(every);
  }
}

export function freePort() {
  return new Promise((resolve, reject) => {
    const server = createServer();
    server.once('error', reject);
    server.listen(0, '127.0.0.1', () => {
      const { port } = server.address();
      server.close(() => resolve(port));
    });
  });
}

export function buildBinaries() {
  const packages = ['platform-api', 'platform-worker', 'platform-mcp'];
  execFileSync('cargo', ['build', '--locked', ...packages.flatMap((name) => ['--package', name])], {cwd: root, stdio: 'inherit'});
}

export function buildPortal() {
  const portal = join(root, 'portal');
  // Dependencies come from the lock file, and their install scripts do not run.
  if (!existsSync(join(portal, 'node_modules'))) {
    execFileSync('npm', ['ci', '--ignore-scripts', '--no-audit', '--no-fund'], {cwd: portal, stdio: 'inherit', shell: true});
  }
  execFileSync('npm', ['run', 'build'], {cwd: portal, stdio: 'inherit', shell: true});
  return join(portal, 'dist');
}

export const teams = {ledger: 'demo-ledger-team', payments: 'demo-payments-team'};
const person = (permissions, ...of) => ({object_id: randomUUID(), permissions, teams: of});

/** Synthetic identities with one purpose each, signed by a key that exists only during the run. */
function identities() {
  const {ledger, payments} = teams;
  return {
    author: person(['reader', 'contributor', 'planner'], ledger),
    evaluator: person(['reader', 'policy_evaluator', 'governance_reader'], ledger),
    viewer: person(['reader'], ledger),
    other: person(['reader', 'contributor'], payments),
    operator: person(['reader', 'operator'], ledger),
    costs: person(['reader', 'cost_reader'], ledger),
    auditor: person(['auditor']),
    demo: person(['reader', 'contributor', 'planner', 'policy_evaluator', 'governance_reader', 'operator', 'cost_reader', 'auditor'], ledger, payments),
  };
}

/** `created` receives the cleanup before the first resource exists, so an early interruption can use it. */
export async function startPlatform(created = () => undefined) {
  const run = randomBytes(5).toString('hex');
  const folder = mkdtempSync(join(tmpdir(), `fabric-phase7-${run}-`));
  const container = `fabric-phase7-${run}`;
  const password = randomBytes(24).toString('hex');
  const port = await freePort();
  const processes = new Set();
  const logs = [];
  const docker = (...args) => execFileSync('docker', args, {encoding: 'utf8', stdio: ['ignore', 'pipe', 'pipe']}).trim();
  const bin = (name) => join(process.env.CARGO_TARGET_DIR ?? join(root, 'target'), 'debug', `${name}${suffix}`);
  const url = (database) => `postgresql://fabric:${password}@127.0.0.1:${port}/${database}?sslmode=disable`;
  let closing;

  // Every caller waits for the same cleanup.
  const close = () => (closing ??= cleanUp());

  async function cleanUp() {
    const exited = [...processes].map((child) => new Promise((resolve) => child.once('exit', resolve)));
    for (const child of processes) child.kill();
    // A running process keeps its working folder open on Windows, and the folder holds the tokens.
    await Promise.race([Promise.all(exited), sleep(5_000)]);
    try {
      // The anonymous data volume of this container goes with it. Nothing else is touched.
      docker('rm', '--force', '--volumes', container);
    } catch (error) {
      if (!String(error.stderr).includes('No such container')) throw error;
    } finally {
      rmSync(folder, {recursive: true, force: true, maxRetries: 10, retryDelay: 300});
    }
  }

  created(close);

  const psql = (database, sql) =>
    docker('exec', container, 'psql', '-U', 'fabric', '-d', database, '-v', 'ON_ERROR_STOP=1', '-Atqc', sql);

  async function startDatabase() {
    docker('run', '--detach', '--name', container, '--label', `fabric.run=${run}`, '--memory', '768m',
      '--publish', `127.0.0.1:${port}:5432`, '--env', 'POSTGRES_USER=fabric', '--env', 'POSTGRES_DB=fabric',
      '--env', `POSTGRES_PASSWORD=${password}`, IMAGE, '-c', 'fsync=off');
    await databaseReady();
  }

  const databaseReady = () => until(() => {
    try {
      // The image's setup server listens on its socket only, so TCP means the final server.
      docker('exec', container, 'pg_isready', '-h', '127.0.0.1', '-U', 'fabric', '-d', 'fabric');
      return true;
    } catch {
      return false;
    }
  }, 'PostgreSQL did not become ready', 60_000, 500);

  function start(name, env, args = []) {
    const child = spawn(bin(name), args, {
      cwd: folder, stdio: ['pipe', 'pipe', 'pipe'],
      // Only what a process needs. The caller's environment may hold unrelated settings.
      env: {PATH: process.env.PATH, SystemRoot: process.env.SystemRoot, RUST_LOG: 'info', ...env},
    });
    const lines = [];
    const collect = (stream, keep) => {
      let rest = '';
      stream.setEncoding('utf8').on('data', (chunk) => {
        const parts = (rest + chunk).split('\n');
        rest = parts.pop();
        for (const line of parts) keep(line);
      });
    };
    collect(child.stderr, (line) => lines.push(line));
    if (name !== 'platform-mcp') collect(child.stdout, (line) => lines.push(line));
    processes.add(child);
    logs.push({name, lines});
    child.once('exit', () => processes.delete(child));
    const stop = () => new Promise((resolve) => {
      if (child.exitCode !== null || child.signalCode !== null) return resolve();
      child.once('exit', resolve);
      child.kill();
    });
    return {child, lines, stop};
  }

  async function startApi(database, env) {
    const apiPort = await freePort();
    const origin = `http://127.0.0.1:${apiPort}`;
    const service = start('platform-api', {DATABASE_URL: url(database), API_LISTEN_ADDR: `127.0.0.1:${apiPort}`,
      DATABASE_ACQUIRE_TIMEOUT_MS: '1500', ...env});
    await until(async () => {
      assert.equal(service.child.exitCode, null, `the API exited\n${service.lines.join('\n')}`);
      return fetch(`${origin}/health/ready`).then((response) => response.ok, () => false);
    }, 'the API did not become ready', 60_000);
    return {...service, origin};
  }

  const workerEnv = (database) => ({DATABASE_URL: url(database), WORKER_POLL_MS: '100', WORKER_MAX_ATTEMPTS: '2',
    WORKER_RETRY_BASE_MS: '300', WORKER_RETRY_MAX_MS: '300', WORKER_CONCURRENCY: '2'});
  const startWorker = (database) => start('platform-worker', workerEnv(database));
  const workerCommand = (database, ...args) => execFileSync(bin('platform-worker'), args, {
    cwd: folder, encoding: 'utf8', env: {PATH: process.env.PATH, SystemRoot: process.env.SystemRoot, ...workerEnv(database)},
  });
  const adminCommand = (database, env, ...args) => execFileSync(bin('platform-api'), args, {
    cwd: folder, encoding: 'utf8', env: {PATH: process.env.PATH, SystemRoot: process.env.SystemRoot, DATABASE_URL: url(database), RUST_LOG: 'error', ...env},
  });

  // Identity configuration of the authenticated instance.
  const {publicKey, privateKey} = generateKeyPairSync('rsa', {modulusLength: 2048});
  const targets = JSON.parse(readFileSync(join(root, 'infra', 'azure', 'targets.example.json'), 'utf8'));
  const [audience, client] = [randomUUID(), randomUUID()];
  const people = identities();
  const {n, e} = publicKey.export({format: 'jwk'});
  const file = (name, content) => {
    const path = join(folder, name);
    writeFileSync(path, content, {mode: 0o600});
    return path;
  };
  const entraEnv = {
    API_AUTH_MODE: 'entra',
    API_AUTH_CONFIG: file('identity.json', JSON.stringify({tenant_id: targets.tenant_id, audience, allowed_clients: [client],
      keys: [{kid: 'local-run', kty: 'RSA', alg: 'RS256', n, e}], principals: Object.values(people)})),
    AZURE_PLAN_TARGETS: file('targets.json', JSON.stringify(targets)),
    // The compiled template that the Bicep validation checks against its sources.
    AZURE_PLAN_TEMPLATE: join(root, 'crates', 'platform-api', 'tests', 'fixtures', 'workload.json'),
    GOVERNANCE_MODE: 'enforced',
    GOVERNANCE_POLICY: join(root, 'infra', 'azure', 'governance', 'policy-bundle.json'),
  };
  function token(name, seconds = 3600) {
    const subject = people[name];
    const now = Math.floor(Date.now() / 1000);
    const encode = (value) => Buffer.from(JSON.stringify(value)).toString('base64url');
    const input = `${encode({alg: 'RS256', kid: 'local-run'})}.${encode({
      ver: '2.0', tid: targets.tenant_id, iss: `https://login.microsoftonline.com/${targets.tenant_id}/v2.0`, aud: audience,
      azp: client, sub: subject.object_id, oid: subject.object_id, exp: now + seconds, nbf: now - 10, scp: 'Fabric.Access'})}`;
    return `${input}.${sign('RSA-SHA256', Buffer.from(input), privateKey).toString('base64url')}`;
  }

  try {
    await startDatabase();
  } catch (error) {
    await close();
    throw error;
  }
  return {
    run, folder, container, logs, people, token, file, psql, start, startApi, startWorker, workerCommand, adminCommand, entraEnv, close, url, bin,
    createDatabase: (name) => psql('fabric', `CREATE DATABASE ${name}`),
    stopDatabase: () => docker('stop', '--time', '5', container),
    async resumeDatabase() {
      docker('start', container);
      await databaseReady();
    },
  };
}

/** Closes the platform after the work, after a failure and after an interruption. */
export async function withPlatform(work) {
  let close = async () => undefined;
  let interrupted = false;
  const interrupt = () => {
    interrupted = true;
    close().catch((error) => console.error(error)).finally(() => process.exit(130));
  };
  // Ctrl+C, a termination request, a closed terminal and Ctrl+Break on Windows.
  const signals = ['SIGINT', 'SIGTERM', 'SIGHUP', ...(process.platform === 'win32' ? ['SIGBREAK'] : [])];
  for (const signal of signals) process.once(signal, interrupt);
  try {
    const platform = await startPlatform((cleanUp) => {
      close = cleanUp;
    });
    return await work(platform);
  } catch (error) {
    // The processes of an interrupted run are gone, so its work fails. The handler ends this process.
    if (interrupted) await new Promise(() => undefined);
    throw error;
  } finally {
    await close();
    for (const signal of signals) process.off(signal, interrupt);
  }
}

/** A client for the standard streams of the MCP server. */
export function mcpClient(platform, env) {
  const server = platform.start('platform-mcp', env);
  const waiting = new Map();
  const invalid = [];
  let rest = '';
  server.child.stdout.setEncoding('utf8').on('data', (chunk) => {
    const lines = (rest + chunk).split('\n');
    rest = lines.pop();
    for (const line of lines) {
      try {
        const message = JSON.parse(line);
        waiting.get(message.id)?.(message);
        waiting.delete(message.id);
      } catch {
        invalid.push(line);
      }
    }
  });
  let next = 0;
  const meta = {'io.modelcontextprotocol/protocolVersion': '2026-07-28', 'io.modelcontextprotocol/clientCapabilities': {},
    'io.modelcontextprotocol/clientInfo': {name: 'fabric-drill', version: '1'}};
  async function request(method, params = {}) {
    const id = (next += 1);
    const reply = new Promise((resolve, reject) => {
      waiting.set(id, resolve);
      setTimeout(() => reject(new Error(`no MCP answer to ${method}\n${server.lines.join('\n')}`)), 15_000).unref();
    });
    server.child.stdin.write(`${JSON.stringify({jsonrpc: '2.0', id, method, params: {...params, _meta: meta}})}\n`);
    return reply;
  }
  return {
    request, invalid, lines: server.lines,
    call: async (name, args = {}) => (await request('tools/call', {name, arguments: args})).result,
    close: () => new Promise((resolve) => {
      server.child.once('exit', (code) => resolve(code));
      server.child.stdin.end();
    }),
  };
}
