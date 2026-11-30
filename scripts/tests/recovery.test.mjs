// Refusals that must hold before any database is touched. The Phase 6 demo covers real PostgreSQL.
import assert from 'node:assert/strict';
import { createHash } from 'node:crypto';
import { appendFileSync, existsSync, mkdtempSync, readFileSync, readdirSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { after, beforeEach, test } from 'node:test';
import { backup, dataLoss, differences, dropRestore, parseIdentity, report, restore, RecoveryError, Server, verifyBackup, verifyRestore } from '../recovery.mjs';

const SOURCE = {system_identifier: '7300000000000000001', database: 'fabric'};
const TARGET = {system_identifier: '7300000000000000002', database: 'fabric_restore_0a1b'};
const EVENT = {event_id: '00000000-0000-4000-8000-000000000001', occurred_at_ms: 900};
const DIGEST = (text) => createHash('sha256').update(text).digest('hex');
const folder = mkdtempSync(join(tmpdir(), 'fabric-recovery-test-'));
after(() => rmSync(folder, {recursive: true, force: true}));

/// Answers the few queries the tool sends and records every operation that would change something.
class Fake {
  constructor(overrides = {}) {
    Object.assign(this, {system: SOURCE.system_identifier, rows: {workload_events: 'a', workload_projection: 'b'}, calls: [], databases: ['fabric'], marker: '', ...overrides});
  }
  identity(database) { return {system_identifier: this.system, database}; }
  now() { return 2_000 + this.calls.length; }
  exists(database) { return this.databases.includes(database); }
  comment() { return this.marker; }
  create(database) { this.calls.push(`create ${database}`); }
  drop(database) { this.calls.push(`drop ${database}`); }
  async dump(_database, _snapshot, file) { writeFileSync(file, 'dump'); }
  async restore(database) { this.calls.push(`restore ${database}`); }
  session() {
    const answer = (sql) => {
      if (sql.includes('pg_export_snapshot')) return '00000003-1';
      if (sql.includes('transaction_timestamp')) return '1000';
      if (sql.includes('FROM pg_class')) return Object.keys(this.rows).join('\n');
      if (sql.includes('string_agg')) return `1|${DIGEST(this.rows[/public\.(\w+)/.exec(sql)[1]])}`;
      if (sql.includes('FROM workload_events')) return `1|${EVENT.event_id}|${EVENT.occurred_at_ms}`;
      if (sql.includes('server_version')) return '17';
      return '';
    };
    return {query: async (sql) => answer(sql), close: async () => {}};
  }
}

let file;
let metadata;
beforeEach(async () => { ({file, metadata} = await backup(new Fake(), SOURCE, folder)); });
const target = (overrides) => new Fake({system: TARGET.system_identifier, ...overrides});
const refused = (promise, message) => assert.rejects(promise, (error) => error instanceof RecoveryError && message.test(error.message));
function edit(change, reseal = false) {
  const value = JSON.parse(readFileSync(`${file}.json`, 'utf8'));
  change(value);
  if (reseal) value.metadata_sha256 = DIGEST(JSON.stringify({...value, metadata_sha256: undefined}));
  writeFileSync(`${file}.json`, JSON.stringify(value));
}

test('a backup records its identity, checksum, snapshot time and fingerprint', async () => {
  const read = await verifyBackup(file);
  assert.deepEqual(read, metadata);
  assert.deepEqual(read.source, SOURCE);
  assert.equal(read.sha256, DIGEST('dump'));
  assert.equal(read.bytes, 4);
  assert.equal(read.consistency_point_ms, 1000);
  assert.deepEqual(read.last_event, EVENT);
  assert.deepEqual(Object.keys(read.tables), ['workload_events', 'workload_projection']);
});

test('a backup needs the named source and never reads a disposable restore', async () => {
  await refused(backup(new Fake({system: '1'}), SOURCE, folder), /not the named source/);
  await refused(backup(target(), TARGET, folder), /not a backup source/);
});

test('a failed dump leaves no file that looks like a backup', async () => {
  const before = readdirSync(folder);
  const broken = new Fake({async dump(_d, _s, path) { writeFileSync(path, 'part'); throw new RecoveryError('pg_dump failed'); }});
  await refused(backup(broken, SOURCE, folder), /pg_dump failed/);
  assert.deepEqual(readdirSync(folder), before);
});

test('a changed, truncated or missing dump is rejected before the target is touched', async () => {
  const server = target();
  appendFileSync(file, 'x');
  await refused(verifyBackup(file), /checksum/);
  await refused(restore(server, file, TARGET), /checksum/);
  writeFileSync(file, 'dum');
  await refused(restore(server, file, TARGET), /checksum/);
  // The same length with other bytes also fails.
  writeFileSync(file, 'dumq');
  await refused(restore(server, file, TARGET), /checksum/);
  rmSync(file);
  await refused(restore(server, file, TARGET), /missing/);
  assert.deepEqual(server.calls, []);
});

test('metadata is versioned, sealed and bound to its file', async () => {
  for (const [change, reseal, message] of [
    [(value) => { value.schema = 'platform.fabric/backup/v2'; }, true, /unsupported/],
    [(value) => { value.events = 7; }, false, /digest/],
    [(value) => { value.source.database = 'other'; }, false, /digest/],
    [(value) => { value.sha256 = DIGEST('other'); }, true, /checksum/],
    [(value) => { value.sha256 = 'abc'; }, true, /digest/],
    [(value) => { value.file = 'other.dump'; }, true, /another file/],
    [(value) => { value.source = null; }, true, /identity/],
    [(value) => { value.consistency_point_ms = 0; }, true, /consistency point/],
    [(value) => { value.tables = {}; }, true, /fingerprint/],
    [(value) => { value.last_event = null; }, true, /disagree/],
  ]) {
    const original = readFileSync(`${file}.json`, 'utf8');
    edit(change, reseal);
    await refused(verifyBackup(file), message);
    writeFileSync(`${file}.json`, original);
  }
  writeFileSync(`${file}.json`, 'not json');
  await refused(verifyBackup(file), /not JSON/);
});

test('a restore accepts only a new database with a disposable name on the named server', async () => {
  for (const database of ['fabric', 'postgres', 'template1', 'fabric_restore_', 'fabric_restore_AB12', 'fabric_restore_0a1b; DROP', 'x_fabric_restore_0a1b']) {
    const server = target();
    await refused(restore(server, file, {...TARGET, database}), /must be named/);
    assert.deepEqual(server.calls, []);
  }
  for (const [server, message] of [
    [target({databases: ['fabric', TARGET.database]}), /already exists/],
    [target({system: '9'}), /not the named target/],
  ]) {
    await refused(restore(server, file, TARGET), message);
    assert.deepEqual(server.calls, []);
  }
  await refused(restore(target(), file, undefined), /must be named/);
});

test('a restore can never target its own source', async () => {
  edit((value) => { value.source = TARGET; }, true);
  const server = target();
  await refused(restore(server, file, TARGET), /cannot be its source/);
  assert.deepEqual(server.calls, []);
});

test('a successful command is not enough and every difference fails the restore', async () => {
  const restored = await restore(target(), file, TARGET);
  assert.equal(restored.tables_compared, 2);
  assert.ok(restored.started_at_ms <= restored.restored_at_ms);
  for (const rows of [
    {workload_events: 'changed', workload_projection: 'b'},
    {workload_projection: 'b'},
    {workload_events: 'a', workload_projection: 'b', extra: 'c'},
  ]) {
    await refused(restore(target({rows}), file, TARGET), /differs from the backup: tables\./);
  }
  const state = {tables: {t: {rows: 1, sha256: 'a'}}, sequences: {s: '4'}, structure: {triggers: 'x'}};
  const change = (group, value) => differences(state, {...state, [group]: value});
  assert.deepEqual(differences(state, structuredClone(state)), []);
  assert.deepEqual(change('sequences', {s: '3'}), ['sequences.s']);
  assert.deepEqual(change('structure', {triggers: 'y'}), ['structure.triggers']);
});

test('integrity and replay must both pass before a restore counts as verified', async () => {
  const restored = await restore(target(), file, TARGET);
  const admin = (result) => (command) => (command === 'verify-integrity' ? JSON.stringify(result) : '');
  const verified = await verifyRestore(target(), restored, admin({verified: true, events: 1}));
  assert.equal(verified.projection_rebuild_matched, true);
  await refused(verifyRestore(target(), restored, admin({verified: false, events: 1})), /does not verify/);
  await refused(verifyRestore(target(), restored, admin({verified: true, events: 0})), /does not verify/);
  const drifting = target();
  const rebuild = (command) => {
    if (command === 'rebuild-projection') drifting.rows.workload_projection = 'other';
    return JSON.stringify({verified: true, events: 1});
  };
  await refused(verifyRestore(drifting, restored, rebuild), /rebuilt projection differs/);
});

test('only a marked restore on the named server can be dropped', () => {
  const marker = 'platform.fabric disposable restore of backup x';
  for (const [server, candidate] of [
    [target({databases: [TARGET.database]}), TARGET],
    [target({databases: [TARGET.database], marker: 'production'}), TARGET],
    [target({databases: [], marker}), TARGET],
    [target({system: '9', databases: [TARGET.database], marker}), TARGET],
    [target({marker}), {...TARGET, database: 'fabric'}],
  ]) {
    assert.throws(() => dropRestore(server, candidate), RecoveryError);
    assert.deepEqual(server.calls, []);
  }
  const server = target({databases: [TARGET.database], marker});
  dropRestore(server, TARGET);
  assert.deepEqual(server.calls, [`drop ${TARGET.database}`]);
});

test('a recovery point exists only when a write followed the backup', () => {
  assert.deepEqual(dataLoss(metadata, {events: 1, last_event: EVENT}, 5_000),
    {incident_at_ms: 5_000, source_events: 1, lost_events: 0, lost_interval_ms: null});
  const later = {events: 3, last_event: {...EVENT, occurred_at_ms: 1_700}};
  assert.deepEqual(dataLoss(metadata, later, 5_000), {incident_at_ms: 5_000, source_events: 3, lost_events: 2, lost_interval_ms: 700});
  assert.throws(() => dataLoss(metadata, {events: 0, last_event: null}, 5_000), RecoveryError);
});

test('a report carries facts and identities and no path or credential', async () => {
  const restored = await restore(target(), file, TARGET);
  const value = report('recovery_drill', metadata, {restored: {...restored, verified_at_ms: 3_000, projection_rebuild_matched: true},
    ready_at_ms: 3_500, loss: dataLoss(metadata, {events: 2, last_event: {...EVENT, occurred_at_ms: 1_500}}, 1_900), completed_at_ms: 4_000});
  assert.deepEqual(Object.keys(value), ['schema', 'report_id', 'kind', 'source', 'backup', 'restore', 'data_loss', 'completed_at_ms']);
  assert.equal(value.restore.tables_compared, 2);
  assert.ok(!JSON.stringify(value).includes(folder));
  const unverified = report('restore_verification', metadata, {restored, completed_at_ms: 4_000});
  assert.equal(unverified.restore.projection_rebuild_matched, false);
});

test('identities and projects are explicit and well formed', () => {
  assert.deepEqual(parseIdentity('73/fabric'), {system_identifier: '73', database: 'fabric'});
  for (const value of [undefined, '', 'fabric', '/fabric', '73/', '73/Fabric', '73/fabric;', '73/fabric/x', 'postgresql://fabric:secret@db/fabric']) {
    assert.throws(() => parseIdentity(value), (error) => error instanceof RecoveryError && !error.message.includes('secret'));
  }
  for (const project of [undefined, '', '../x', 'a b', '-f']) assert.throws(() => new Server({project}), RecoveryError);
  const server = new Server({project: 'fabric-test', env: {POSTGRES_PASSWORD: 'private-value'}});
  assert.ok(!JSON.stringify(server.psql('fabric')).includes('private-value'));
  assert.ok(existsSync(file));
});
