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
  assert.equal(workload.costAllocation, `${workload.owner}--${workload.workload}`);
}

// The Rust evaluator tests read this committed copy, so it must equal the current compiler output.
const fixture = join(root, 'crates', 'platform-api', 'tests', 'fixtures', 'workload.json');
assert.deepEqual(read(fixture), read(output, 'workload.json'), 'refresh the compiled workload fixture');

// Each bundle rule traces to one Azure definition or is declared local-only.
const bundle = read(source, 'governance', 'policy-bundle.json');
const definitions = read(output, 'governance', 'definitions.json');
const definitionNames = new Set([
  ...definitions.resources.filter(({name}) => !name.startsWith('[')).map(({name}) => name),
  ...[...definitions.variables.tagPolicies, ...definitions.variables.storagePolicies].map(({name}) => `fabric-${name}`),
]);
const references = bundle.rules.filter((rule) => rule.azure_reference !== null);
for (const rule of references) {
  assert.equal(rule.azure_reference, rule.id);
  assert.ok(definitionNames.delete(`fabric-${rule.id}`), `no Azure definition for ${rule.id}`);
}
assert.deepEqual(bundle.rules.filter((rule) => rule.azure_reference === null).map(({id}) => id), ['artifact-structure']);
assert.deepEqual(references.filter((rule) => rule.effect === 'audit').map(({id}) => id), ['storage-private-endpoint']);
assert.deepEqual([...definitionNames].sort(), ['fabric-private-subnets', 'fabric-resource-group-tags']);
const initiative = JSON.stringify(read(output, 'governance', 'initiative.json').resources);
for (const reference of ['allowed-locations', 'storage-private-endpoint', 'resource-group-tags', 'private-subnets']) {
  assert.ok(initiative.includes(`'policyDefinitionReferenceId', '${reference}'`), reference);
}
assert.deepEqual(parameters('governance-initiative').allowedLocations, bundle.allowed_locations);
const assignment = parameters('governance-assignment-production');
assert.deepEqual(assignment.allowedLocations, bundle.allowed_locations);
assert.equal(assignment.enforcementMode, 'DoNotEnforce');
assert.deepEqual(parameters('governance-budget-sandbox').thresholds, [50, 80, 100]);
// Deployment, validation and what-if are separate operations, and none of them may become a wildcard,
// a deletion, an access grant or data access.
const [deployer] = read(output, 'workload-roles.json').resources.filter(({properties}) => properties.roleName.includes('workload deployer'));
const [{actions, dataActions}] = deployer.properties.permissions;
for (const operation of ['read', 'write', 'validate/action', 'whatIf/action', 'operations/read', 'operationStatuses/read']) {
  assert.ok(actions.includes(`Microsoft.Resources/deployments/${operation}`), `the workload deployer lacks deployments/${operation}`);
}
assert.ok(actions.every((action) => !/\*|\/delete$|^Microsoft\.Authorization\/|listkeys/i.test(action)), 'the workload deployer is too broad');
assert.deepEqual(dataActions, []);
console.log(`Policy traceability: ${references.length} rules map to Azure definitions, 1 is local-only, 2 definitions are Azure-only.`);
console.log(`Bicep ${bicepVersion}: ${templateFiles.length} templates linted and compiled, ${parameterFiles.length} parameter sets compiled and checked.`);
