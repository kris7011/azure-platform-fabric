// Logical backup, verification and restore of the platform database through Docker Compose.
// A restore writes only to a database that this tool created. Nothing here provides point-in-time recovery.
import { execFileSync, spawn } from 'node:child_process';
import { createHash, randomBytes, randomUUID } from 'node:crypto';
import { createReadStream, createWriteStream, existsSync, mkdirSync, readFileSync, renameSync, rmSync, statSync, writeFileSync } from 'node:fs';
import { basename, dirname, join, resolve } from 'node:path';
import { pipeline } from 'node:stream/promises';
import { fileURLToPath } from 'node:url';
import { parseArgs } from 'node:util';

export const BACKUP_SCHEMA = 'platform.fabric/backup/v1';
export const REPORT_SCHEMA = 'platform.fabric/recovery-report/v1';
const root = fileURLToPath(new URL('..', import.meta.url));
const RESTORE_NAME = /^fabric_restore_[a-z0-9]{4,32}$/;
const SOURCE_NAME = /^[a-z0-9_]{1,63}$/;
const SHA256 = /^[0-9a-f]{64}$/;
const MARKER = 'platform.fabric disposable restore of backup ';
// Row text depends on these settings, so both sides of a comparison fix them.
const SESSION = "SET timezone='UTC'; SET datestyle='ISO, YMD'; SET intervalstyle='iso_8601'; SET extra_float_digits=1; SET bytea_output='hex';";

export class RecoveryError extends Error {}
const refuse = (condition, message) => { if (!condition) throw new RecoveryError(message); };
const sha256 = (text) => createHash('sha256').update(text).digest('hex');

export function parseIdentity(text) {
  const match = /^(\d{1,20})\/([a-z0-9_]{1,63})$/.exec(text ?? '');
  refuse(match, 'give a database identity as SYSTEM_IDENTIFIER/DATABASE, as printed by the identity command');
  return {system_identifier: match[1], database: match[2]};
}
export const sameIdentity = (a, b) => a.system_identifier === b.system_identifier && a.database === b.database;
export const newRestoreName = () => `fabric_restore_${randomBytes(6).toString('hex')}`;

/// PostgreSQL inside one Compose project. Commands run in the database container over its local
/// socket, so no password appears in an argument, a file or an output.
export class Server {
  constructor({project, files = ['compose.yaml'], service = 'db', env = process.env}) {
    refuse(/^[a-z0-9][a-z0-9_-]{0,62}$/.test(project ?? ''), 'name the Compose project explicitly');
    this.service = service;
    this.base = ['compose', '--project-name', project, ...files.flatMap(file => ['-f', resolve(root, file)]), '--profile', 'worker'];
    this.options = {cwd: root, env, encoding: 'utf8', maxBuffer: 16 * 1024 * 1024};
  }

  args(...command) { return [...this.base, 'exec', '-T', this.service, ...command]; }
  psql(database) { return this.args('psql', '-X', '-q', '-At', '-v', 'ON_ERROR_STOP=1', '-U', 'fabric', '-d', database); }

  run(...command) {
    try {
      return execFileSync('docker', this.args(...command), {...this.options, stdio: ['ignore', 'pipe', 'pipe']}).trim();
    } catch {
      // Client output can contain stored values, so only the tool name is reported.
      throw new RecoveryError(`${command[0]} failed`);
    }
  }

  query(database, sql) {
    try {
      return execFileSync('docker', this.psql(database), {...this.options, input: sql, stdio: ['pipe', 'pipe', 'pipe']}).trim();
    } catch {
      throw new RecoveryError('a database query failed');
    }
  }

  identity(database) {
    refuse(SOURCE_NAME.test(database), 'invalid database name');
    const [system_identifier, name] = this.query(database, 'SELECT system_identifier, current_database() FROM pg_control_system();').split('|');
    return {system_identifier, database: name};
  }

  now() { return Number(this.query('postgres', 'SELECT floor(extract(epoch FROM clock_timestamp()) * 1000)::bigint;')); }
  exists(database) { return this.query('postgres', `SELECT count(*) FROM pg_database WHERE datname = '${database}';`) === '1'; }
  comment(database) {
    return this.query('postgres', `SELECT shobj_description(oid, 'pg_database') FROM pg_database WHERE datname = '${database}';`);
  }
  create(database, comment) {
    this.query('postgres', `CREATE DATABASE ${database} TEMPLATE template0;`);
    this.query('postgres', `COMMENT ON DATABASE ${database} IS '${comment}';`);
  }
  drop(database) { this.query('postgres', `DROP DATABASE ${database} WITH (FORCE);`); }
  session(database) { return new Session(this, database); }

  async dump(database, snapshot, file) {
    await this.#stream(this.args('pg_dump', '-U', 'fabric', '-d', database, '--format=custom', '--no-owner', '--no-privileges',
      `--snapshot=${snapshot}`), (child) => pipeline(child.stdout, createWriteStream(file, {flags: 'wx', mode: 0o600})), 'pg_dump');
  }

  async restore(database, file) {
    await this.#stream(this.args('pg_restore', '-U', 'fabric', '-d', database, '--exit-on-error', '--single-transaction',
      '--no-owner', '--no-privileges'), (child) => pipeline(createReadStream(file), child.stdin), 'pg_restore');
  }

  async #stream(args, transfer, name) {
    const child = spawn('docker', args, {cwd: root, env: this.options.env, stdio: ['pipe', 'pipe', 'ignore']});
    const ended = new Promise((done, fail) => child.on('error', fail).on('close', done));
    if (name === 'pg_dump') child.stdin.end(); else child.stdout.resume();
    const [moved, code] = await Promise.allSettled([transfer(child), ended]);
    refuse(moved.status === 'fulfilled' && code.value === 0, `${name} failed`);
  }
}

/// One psql process, so that a transaction and its exported snapshot outlive a single command.
class Session {
  constructor(server, database) {
    this.child = spawn('docker', server.psql(database), {cwd: root, env: server.options.env, stdio: ['pipe', 'pipe', 'ignore']});
    this.child.stdin.on('error', () => {});
    this.buffer = '';
    this.waiting = null;
    this.child.stdout.setEncoding('utf8').on('data', (text) => { this.buffer += text; this.waiting?.(); });
    this.closed = new Promise((done) => this.child.on('close', () => { this.ended = true; this.waiting?.(); done(); }).on('error', done));
  }

  async query(sql) {
    const mark = `done-${randomUUID()}`;
    this.child.stdin.write(`${sql}\n\\echo ${mark}\n`);
    for (;;) {
      const end = this.buffer.indexOf(mark);
      if (end >= 0) {
        const output = this.buffer.slice(0, end).trim();
        this.buffer = this.buffer.slice(end + mark.length);
        return output;
      }
      refuse(!this.ended, 'a database session ended unexpectedly');
      await new Promise((wake) => { this.waiting = wake; });
    }
  }

  async close() { this.child.stdin.end(); await this.closed; }
}

/// Row counts and content digests of every table, and the position of every sequence.
export async function fingerprint(session) {
  await session.query(SESSION);
  const names = (await session.query("SELECT relname FROM pg_class WHERE relnamespace = 'public'::regnamespace AND relkind IN ('r', 'p') ORDER BY 1;")).split(/\r?\n/).filter(Boolean);
  const tables = {};
  for (const name of names) {
    refuse(SOURCE_NAME.test(name), 'a table has an unexpected name');
    const [rows, digest] = (await session.query(`SELECT count(*), encode(sha256(convert_to(coalesce(string_agg(h, '' ORDER BY h COLLATE "C"), ''), 'UTF8')), 'hex')
      FROM (SELECT encode(sha256(convert_to(t::text, 'UTF8')), 'hex') AS h FROM public.${name} t) hashed;`)).split('|');
    tables[name] = {rows: Number(rows), sha256: digest};
  }
  const sequences = {};
  for (const line of (await session.query("SELECT sequencename, coalesce(last_value, 0) FROM pg_sequences WHERE schemaname = 'public' ORDER BY 1;")).split(/\r?\n/).filter(Boolean)) {
    const [name, value] = line.split('|');
    sequences[name] = value;
  }
  const columns = sha256(await session.query(`SELECT table_name, column_name, data_type, is_nullable FROM information_schema.columns
    WHERE table_schema = 'public' ORDER BY table_name COLLATE "C", column_name COLLATE "C";`));
  const constraints = sha256(await session.query(`SELECT conrelid::regclass::text, conname, pg_get_constraintdef(oid) FROM pg_constraint
    WHERE connamespace = 'public'::regnamespace ORDER BY conrelid::regclass::text COLLATE "C", conname;`));
  const triggers = sha256(await session.query(`SELECT tgrelid::regclass::text, tgname, tgenabled, pg_get_triggerdef(oid) FROM pg_trigger
    WHERE NOT tgisinternal ORDER BY tgrelid::regclass::text COLLATE "C", tgname;`));
  return {tables, sequences, structure: {columns, constraints, triggers}};
}

/// Every difference between two fingerprints, named without any stored value.
export function differences(expected, actual) {
  const found = [];
  for (const group of ['tables', 'sequences', 'structure']) {
    for (const name of new Set([...Object.keys(expected[group]), ...Object.keys(actual[group])])) {
      if (JSON.stringify(expected[group][name]) !== JSON.stringify(actual[group][name])) found.push(`${group}.${name}`);
    }
  }
  return found;
}

async function lastEvent(session) {
  const [events, event, occurred] = (await session.query(`SELECT (SELECT count(*) FROM workload_events), e.event_id, e.timestamp_unix_ms
    FROM (SELECT 1) one LEFT JOIN (SELECT event_id, timestamp_unix_ms FROM workload_events
      ORDER BY timestamp_unix_ms DESC, event_id DESC LIMIT 1) e ON true;`)).split('|');
  return {events: Number(events), last_event: event ? {event_id: event, occurred_at_ms: Number(occurred)} : null};
}

const seal = (metadata) => sha256(JSON.stringify({...metadata, metadata_sha256: undefined}));
const metadataPath = (file) => `${file}.json`;

async function hashFile(file) {
  const hash = createHash('sha256');
  await pipeline(createReadStream(file), hash);
  return hash.digest('hex');
}

/// Dumps the source and fingerprints it from the same exported snapshot.
export async function backup(server, expected, directory) {
  const actual = server.identity(expected.database);
  refuse(sameIdentity(actual, expected), 'the connected database is not the named source');
  refuse(!RESTORE_NAME.test(expected.database), 'a disposable restore is not a backup source');
  mkdirSync(directory, {recursive: true});
  const backup_id = randomUUID();
  const file = join(directory, `${expected.database}-${backup_id}.dump`);
  const partial = `${file}.partial`;
  const session = server.session(expected.database);
  try {
    await session.query('BEGIN ISOLATION LEVEL REPEATABLE READ READ ONLY;');
    const snapshot = await session.query('SELECT pg_export_snapshot();');
    refuse(/^[0-9A-Fa-f-]{1,40}$/.test(snapshot), 'no snapshot was exported');
    const consistency_point_ms = Number(await session.query('SELECT floor(extract(epoch FROM transaction_timestamp()) * 1000)::bigint;'));
    await server.dump(expected.database, snapshot, partial);
    const state = await fingerprint(session);
    const history = await lastEvent(session);
    const server_version = await session.query('SHOW server_version;');
    const metadata = {schema: BACKUP_SCHEMA, backup_id, source: actual, server_version, format: 'pg_dump custom',
      consistency_point_ms, ...history, file: basename(file), bytes: statSync(partial).size, sha256: await hashFile(partial), ...state};
    metadata.metadata_sha256 = seal(metadata);
    renameSync(partial, file);
    writeFileSync(metadataPath(file), `${JSON.stringify(metadata, null, 2)}\n`, {flag: 'wx', mode: 0o600});
    return {file, metadata};
  } catch (error) {
    rmSync(partial, {force: true});
    throw error;
  } finally {
    await session.close();
  }
}

function readMetadata(file) {
  refuse(existsSync(file) && existsSync(metadataPath(file)), 'the backup or its metadata is missing');
  refuse(statSync(metadataPath(file)).size <= 1024 * 1024, 'the backup metadata is too large');
  let metadata;
  try {
    metadata = JSON.parse(readFileSync(metadataPath(file), 'utf8'));
  } catch {
    throw new RecoveryError('the backup metadata is not JSON');
  }
  return metadata;
}

/// Checks the metadata and the file before anything else uses them. The digests detect corruption
/// and careless edits. They are not signatures.
export async function verifyBackup(file) {
  const metadata = readMetadata(file);
  refuse(metadata?.schema === BACKUP_SCHEMA, 'unsupported backup metadata');
  refuse(SHA256.test(metadata.sha256) && metadata.metadata_sha256 === seal(metadata), 'the backup metadata does not match its digest');
  parseIdentity(`${metadata.source?.system_identifier}/${metadata.source?.database}`);
  refuse(metadata.file === basename(file), 'the metadata describes another file');
  refuse(Number.isSafeInteger(metadata.consistency_point_ms) && metadata.consistency_point_ms > 0, 'the consistency point is missing');
  refuse(Object.keys(metadata.tables ?? {}).length > 0 && metadata.structure && metadata.sequences, 'the fingerprint is missing');
  refuse((metadata.events > 0) === (metadata.last_event !== null), 'the event count and last event disagree');
  refuse(statSync(file).size === metadata.bytes && await hashFile(file) === metadata.sha256, 'the backup does not match its checksum');
  return metadata;
}

/// Creates a new disposable database, restores into it and compares everything with the snapshot.
/// The caller names the target server and database explicitly, and an existing database is refused.
export async function restore(server, file, target) {
  const metadata = await verifyBackup(file);
  refuse(RESTORE_NAME.test(target?.database ?? ''), 'a restore target must be named fabric_restore_ followed by 4 to 32 lowercase letters or digits');
  refuse(!sameIdentity(target, metadata.source), 'a restore target cannot be its source');
  refuse(server.identity('postgres').system_identifier === target.system_identifier, 'the connected server is not the named target');
  refuse(!server.exists(target.database), 'the restore target already exists');
  const started_at_ms = server.now();
  server.create(target.database, MARKER + metadata.backup_id);
  await server.restore(target.database, file);
  const restored_at_ms = server.now();
  const session = server.session(target.database);
  try {
    await session.query('BEGIN ISOLATION LEVEL REPEATABLE READ READ ONLY;');
    const found = differences(metadata, await fingerprint(session));
    refuse(found.length === 0, `the restored database differs from the backup: ${found.join(', ')}`);
  } finally {
    await session.close();
  }
  return {metadata, target, started_at_ms, restored_at_ms, tables_compared: Object.keys(metadata.tables).length};
}

/// Deletes a restore that this tool created, and nothing else.
export function dropRestore(server, target) {
  refuse(RESTORE_NAME.test(target?.database ?? ''), 'only a disposable restore can be dropped');
  refuse(server.identity('postgres').system_identifier === target.system_identifier, 'the connected server is not the named target');
  refuse(server.exists(target.database) && server.comment(target.database).startsWith(MARKER), 'the database was not created by this tool');
  server.drop(target.database);
}

/// Replays history into the projection twice and compares it with the restored projection.
/// `admin` runs one platform-api command against the target and returns its output.
export async function verifyRestore(server, restored, admin) {
  const {database} = restored.target;
  const projection = async () => {
    const session = server.session(database);
    try { return (await fingerprint(session)).tables.workload_projection.sha256; } finally { await session.close(); }
  };
  const integrity = JSON.parse(admin('verify-integrity'));
  refuse(integrity.verified === true && integrity.events === restored.metadata.events, 'the restored state does not verify');
  const before = await projection();
  for (let pass = 0; pass < 2; pass += 1) {
    admin('rebuild-projection');
    refuse(await projection() === before, 'the rebuilt projection differs from the restored one');
  }
  return {...restored, integrity, projection_rebuild_matched: true, verified_at_ms: server.now()};
}

/// What the source had that the restore lacks. Without a later write there is no observed recovery point.
export function dataLoss(metadata, source, incident_at_ms) {
  refuse(source.events >= metadata.events, 'the source has fewer events than its backup');
  const lost_events = source.events - metadata.events;
  return {incident_at_ms, source_events: source.events, lost_events,
    lost_interval_ms: lost_events > 0 ? Math.max(0, source.last_event.occurred_at_ms - metadata.consistency_point_ms) : null};
}

export async function sourceState(server, database) {
  const session = server.session(database);
  try { return await lastEvent(session); } finally { await session.close(); }
}

/// Builds the versioned report that `platform-api record-recovery` validates and records.
export function report(kind, metadata, {restored = null, ready_at_ms = null, loss = null, completed_at_ms}) {
  const restoreFacts = restored && {target: restored.target, started_at_ms: restored.started_at_ms, restored_at_ms: restored.restored_at_ms,
    verified_at_ms: restored.verified_at_ms, ready_at_ms, tables_compared: restored.tables_compared,
    projection_rebuild_matched: restored.projection_rebuild_matched === true};
  return {schema: REPORT_SCHEMA, report_id: randomUUID(), kind, source: metadata.source,
    backup: {sha256: metadata.sha256, bytes: metadata.bytes, consistency_point_ms: metadata.consistency_point_ms,
      events: metadata.events, last_event: metadata.last_event},
    restore: restoreFacts, data_loss: loss, completed_at_ms};
}

/// Runs `platform-api` against one database of a Compose project. The URL is passed by environment.
export function adminFor(server, database, password) {
  return (...command) => {
    const env = {...server.options.env, DATABASE_URL: `postgresql://fabric:${password}@${server.service}:5432/${database}?sslmode=disable`};
    try {
      return execFileSync('docker', [...server.base, 'run', '--rm', '--no-deps', '-T', '-e', 'DATABASE_URL', 'api', ...command],
        {...server.options, env, stdio: ['ignore', 'pipe', 'pipe']}).trim().split(/\r?\n/).at(-1);
    } catch {
      throw new RecoveryError(`platform-api ${command[0]} failed`);
    }
  };
}

const USAGE = `Usage: node scripts/recovery.mjs COMMAND --project NAME [--file COMPOSE_FILE]...
  identity [--database fabric]                         print SYSTEM_IDENTIFIER/DATABASE
  backup --source IDENTITY [--out backups]             write a dump and its metadata
  verify BACKUP                                        check a dump against its metadata
  restore BACKUP --target IDENTITY                     create, restore, compare, verify and rebuild
  drop --target IDENTITY                               delete a database that restore created`;

async function main() {
  const {values, positionals} = parseArgs({allowPositionals: true, options: {project: {type: 'string'}, file: {type: 'string', multiple: true},
    database: {type: 'string', default: 'fabric'}, source: {type: 'string'}, target: {type: 'string'}, out: {type: 'string', default: join(root, 'backups')}}});
  const [command, argument] = positionals;
  const server = () => new Server({project: values.project, files: values.file});
  const print = (value) => console.log(JSON.stringify(value, null, 2));
  const summary = ({backup_id, source, consistency_point_ms, events, last_event, bytes, sha256: digest, tables}) =>
    ({backup_id, source, consistency_point_ms, events, last_event, bytes, sha256: digest, tables: Object.keys(tables).length});
  if (command === 'identity') {
    const {system_identifier, database} = server().identity(values.database);
    console.log(`${system_identifier}/${database}`);
  } else if (command === 'backup') {
    const {file, metadata} = await backup(server(), parseIdentity(values.source), resolve(values.out));
    print({file, ...summary(metadata)});
  } else if (command === 'verify' && argument) {
    print(summary(await verifyBackup(resolve(argument))));
  } else if (command === 'restore' && argument) {
    refuse(process.env.POSTGRES_PASSWORD, 'set POSTGRES_PASSWORD to the password of the target project');
    const [target, connection] = [parseIdentity(values.target), server()];
    const restored = await restore(connection, resolve(argument), target);
    const verified = await verifyRestore(connection, restored, adminFor(connection, target.database, process.env.POSTGRES_PASSWORD));
    const {started_at_ms, restored_at_ms, verified_at_ms, tables_compared, projection_rebuild_matched, integrity} = verified;
    print({target, started_at_ms, restored_at_ms, verified_at_ms, tables_compared, projection_rebuild_matched, integrity});
  } else if (command === 'drop') {
    dropRestore(server(), parseIdentity(values.target));
  } else {
    throw new RecoveryError(USAGE);
  }
}

if (process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  main().catch((error) => {
    console.error(error instanceof RecoveryError ? error.message : `recovery failed: ${error.code ?? error.name}`);
    process.exitCode = 1;
  });
}
