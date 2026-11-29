import assert from 'node:assert/strict';
import { readFileSync, readdirSync, mkdirSync } from 'node:fs';
import { join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { bicep, bicepVersion, compile } from './bicep-toolchain.mjs';

const root = fileURLToPath(new URL('..', import.meta.url));
const source = join(root, 'infra', 'azure');
const output = resolve(process.argv[2] ?? join(root, '.local-tools', 'phase4-bicep'));
const run = await bicep();
assert.match(run('--version'), new RegExp(`\\b${bicepVersion.replaceAll('.', '\\.')}\\b`));
mkdirSync(output, {recursive: true});
const templateFiles = readdirSync(source, {recursive: true}).filter((file) => file.endsWith('.bicep'));
for (const file of templateFiles.sort()) {
  run('lint', join(source, file), '--no-restore');
  compile(run, 'build', join(source, file), join(output, file.replace(/\.bicep$/, '.json')));
}
const parametersDir = join(source, 'parameters');
const parameterFiles = readdirSync(parametersDir).filter((file) => file.endsWith('.bicepparam'));
for (const file of parameterFiles) {
  compile(run, 'build-params', join(parametersDir, file), join(output, 'parameters', file.replace(/\.bicepparam$/, '.json')));
}
const read = (...parts) => JSON.parse(readFileSync(join(...parts), 'utf8'));
const parameters = (name) => Object.fromEntries(Object.entries(read(output, 'parameters', `${name}.json`).parameters)
  .map(([key, entry]) => [key, entry.value]));
const targets = read(source, 'targets.example.json');
const bootstrap = parameters('bootstrap');
assert.equal(bootstrap.rootGroupId, targets.tenant_id);
assert.equal(new Set(Object.values(bootstrap.subscriptionIds)).size, Object.keys(bootstrap.subscriptionIds).length);
assert.equal(bootstrap.subscriptionIds.connectivity, targets.hub.subscription_id);
for (const environment of ['hub', 'development', 'production', 'sandbox']) {
  const target = targets[environment];
  const values = parameters(environment === 'hub' ? 'hub' : `spoke-${environment}`);
  assert.equal(values.location, target.region);
  assert.equal(values.addressPrefix, target.network.address);
  assert.equal(values.workloadPrefix, target.network.workloads);
  assert.equal(values.endpointPrefix, target.network.private_endpoints);
  if (environment === 'hub') continue;
  assert.equal(bootstrap.subscriptionIds[environment], target.subscription_id);
  assert.equal(values.hubSubscriptionId, targets.hub.subscription_id);
  assert.equal(values.environment, environment);
  const workload = parameters(`workload-${environment}`);
  assert.equal(workload.environment, environment);
  assert.equal(workload.location, target.region);
  assert.match(workload.storageAccountName, /^[a-z0-9]{3,24}$/);
}
console.log(`Bicep ${bicepVersion}: ${templateFiles.length} templates linted and compiled, ${parameterFiles.length} parameter sets compiled and checked.`);
