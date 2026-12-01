// Compares the locked Rust and npm dependencies with the OSV database. It sends public package names and versions only.
// An advisory fails the check unless accepted-advisories.json lists it with a reason and an expiry date.
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { join } from 'node:path';
import { fileURLToPath } from 'node:url';

const root = fileURLToPath(new URL('..', import.meta.url));
const read = (...parts) => readFileSync(join(root, ...parts), 'utf8');

const crates = read('Cargo.lock').split('[[package]]').slice(1)
  .filter((block) => block.includes('source = "registry+'))
  .map((block) => ({ecosystem: 'crates.io', name: /^name = "(.+)"$/m.exec(block)[1], version: /^version = "(.+)"$/m.exec(block)[1]}));
const modules = Object.entries(JSON.parse(read('portal', 'package-lock.json')).packages)
  .filter(([path, {version}]) => path && version)
  .map(([path, {version}]) => ({ecosystem: 'npm', name: path.slice(path.lastIndexOf('node_modules/') + 13), version}));
const packages = [...crates, ...modules];
assert.ok(crates.length > 100 && modules.length > 100, 'a lock file was not read completely');

const {schema, accepted} = JSON.parse(read('infra', 'security', 'accepted-advisories.json'));
assert.equal(schema, 'platform.fabric/accepted-advisories/v1');
const today = new Date().toISOString().slice(0, 10);
for (const {id, reason, expires} of accepted) {
  assert.ok(id && reason?.length > 20 && expires > today, `${id} needs a reason and a future expiry`);
}
const allowed = new Set(accepted.map(({id}) => id));

const found = [];
for (let start = 0; start < packages.length; start += 500) {
  const batch = packages.slice(start, start + 500);
  const response = await fetch('https://api.osv.dev/v1/querybatch', {
    method: 'POST', headers: {'Content-Type': 'application/json'}, signal: AbortSignal.timeout(60_000),
    body: JSON.stringify({queries: batch.map(({ecosystem, name, version}) => ({package: {ecosystem, name}, version}))}),
  });
  assert.equal(response.status, 200, 'the advisory database did not answer');
  const {results} = await response.json();
  assert.equal(results.length, batch.length);
  results.forEach(({vulns = []}, index) => vulns.forEach(({id}) => found.push({id, ...batch[index]})));
}
for (const {id, ecosystem, name, version} of found) {
  console.log(`${allowed.has(id) ? 'accepted' : 'OPEN'} ${id} ${ecosystem} ${name} ${version}`);
}
console.log(`${crates.length} crates and ${modules.length} npm packages checked, ${found.length} advisories.`);
assert.ok(found.every(({id}) => allowed.has(id)), 'review the open advisories');
