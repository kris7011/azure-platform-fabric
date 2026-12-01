// Starts the documented Compose quickstart with the portal overlay and checks what a browser would receive.
import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import { randomBytes } from 'node:crypto';
import { join } from 'node:path';
import { root } from './local-platform.mjs';

const project = `fabric-portal-${randomBytes(5).toString('hex')}`;
const options = {cwd: root, encoding: 'utf8', maxBuffer: 16 * 1024 * 1024, stdio: ['ignore', 'pipe', 'inherit'], env: {...process.env,
  POSTGRES_PASSWORD: randomBytes(24).toString('hex'), API_PORT: '0', COMPOSE_PARALLEL_LIMIT: '1'}};
const docker = (args, overrides) => execFileSync('docker', ['compose', '--project-name', project,
  '-f', join(root, 'compose.yaml'), '-f', join(root, 'compose.portal.yaml'), '--profile', 'worker', ...args], {...options, ...overrides}).trim();
const compose = (...args) => docker(args);

try {
  compose('build', '--build-arg', `CARGO_BUILD_JOBS=${process.env.CARGO_BUILD_JOBS ?? '1'}`);
  compose('up', '--no-build', '--detach', '--wait', '--wait-timeout', '120');
  const address = compose('port', 'api', '8080');
  assert.match(address, /^127\.0\.0\.1:\d+$/);
  const origin = `http://${address}`;
  const page = await fetch(`${origin}/portal/`);
  assert.equal(page.status, 200);
  assert.match(page.headers.get('content-security-policy'), /^default-src 'none'/);
  const [, script] = /src="(\/portal\/assets\/[^"]+\.js)"/.exec(await page.text());
  const asset = await fetch(origin + script);
  assert.equal(asset.status, 200);
  assert.equal(asset.headers.get('content-type'), 'text/javascript; charset=utf-8');
  const session = await (await fetch(`${origin}/v1/session`)).json();
  assert.deepEqual([session.auth_mode, session.capabilities.assistance, session.capabilities.cloud_execution],
    ['trusted_local', 'deterministic_rules', false]);
  // The mount is read-only, and the process is not root.
  assert.throws(() => docker(['exec', '-T', 'api', 'busybox', 'touch', '/portal/x'], {stdio: 'pipe'}), /Read-only|Permission/);
  console.log('The portal overlay serves the built portal with its policy.');
} finally {
  compose('down', '--volumes', '--rmi', 'local');
}
