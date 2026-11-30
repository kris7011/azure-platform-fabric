// Validates the observability configuration without starting it. Each component checks its own files
// in a container without network access, and the static checks compare them with the metric inventory.
import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import { existsSync, mkdirSync, mkdtempSync, readFileSync, readdirSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { fileURLToPath } from 'node:url';

const root = fileURLToPath(new URL('..', import.meta.url));
const folder = join(root, 'infra', 'observability');
const read = (...parts) => readFileSync(join(folder, ...parts), 'utf8');
const overlay = readFileSync(join(root, 'compose.observability.yaml'), 'utf8');
const dockerfile = read('Dockerfile');

// Every image is pinned by version and digest, in the place where Compose or Docker uses it.
const images = [...`${overlay}\n${dockerfile}`.matchAll(/^\s*(?:image:|FROM) (\S+)/gm)].map(([, image]) => image);
assert.equal(images.length, 5);
for (const image of images) assert.match(image, /^[a-z/-]+:v?\d+(\.\d+){1,2}(-[a-z]+)?@sha256:[0-9a-f]{64}$/, image);
const image = (name) => images.find(candidate => candidate.startsWith(`${name}:`));

const docker = (mount, entrypoint, reference, ...args) => {
  const command = ['run', '--rm', '--network', 'none', '--cap-drop', 'ALL', '--security-opt', 'no-new-privileges',
    '--volume', `${mount}:/check:ro`, ...(entrypoint ? ['--entrypoint', entrypoint] : []), reference, ...args];
  try {
    return execFileSync('docker', command, {encoding: 'utf8', stdio: ['ignore', 'pipe', 'pipe'], maxBuffer: 16 * 1024 * 1024});
  } catch (error) {
    console.error(`${error.stdout ?? ''}${error.stderr ?? ''}`);
    throw new Error(`${reference.split('@')[0]} rejected its configuration`);
  }
};
const promtool = (mount, ...args) => docker(mount, 'promtool', image('prom/prometheus'), ...args);

const inventory = JSON.parse(read('metrics.json'));
assert.equal(inventory.schema, 'platform.fabric/metric-inventory/v1');
const metrics = new Map();
for (const item of Object.values(inventory.instruments)) {
  const labels = Object.fromEntries(Object.entries(item.labels).map(([name, values]) => [name.replaceAll('.', '_'), new Set(values)]));
  const suffixes = item.type === 'histogram' ? ['_bucket', '_count', '_sum'] : [''];
  for (const suffix of suffixes) metrics.set(item.prometheus + suffix, suffix === '_bucket' ? {...labels, le: null} : labels);
}
// The bound on series for one process. It must stay small whatever callers send.
let series = 0;
for (const item of Object.values(inventory.instruments)) {
  const combinations = Object.values(item.labels).reduce((total, values) => total * values.length, 1);
  assert.ok(Object.values(item.labels).every(values => values.length <= 40 && new Set(values).size === values.length), item.prometheus);
  series += combinations * (item.type === 'histogram' ? 17 : 1);
}
const limit = Number(/job_name: fabric\n[\s\S]*?sample_limit: (\d+)/.exec(read('prometheus', 'prometheus.yaml'))[1]);
assert.ok(series * 5 <= limit, `five processes could exceed the scrape limit with ${series} series each`);
const forbidden = /workload|owner|team|user|principal|tenant|subscription|correlation|job_id|trace|email|token|secret|url|path/;
for (const labels of metrics.values()) for (const name of Object.keys(labels)) assert.doesNotMatch(name, forbidden);

// The scrape keeps exactly the listed labels, so an unlisted one cannot reach storage.
const keep = /regex: (__name__\|\S+)\n\s+action: labelkeep/.exec(read('prometheus', 'prometheus.yaml'))[1].split('|');
const used = new Set([...metrics.values()].flatMap(labels => Object.keys(labels)));
assert.deepEqual(new Set(keep), new Set(['__name__', 'job', 'instance', ...used]));

// Rules and alerts, read with the line structure that this repository uses.
const ruleFiles = ['recording.yaml', 'slo.yaml', 'alerts.yaml'];
const rules = ruleFiles.map(name => read('prometheus', name)).join('\n');
const recorded = new Set([...rules.matchAll(/- record: (\S+)/g)].map(([, name]) => name));
const alerts = [...rules.matchAll(/- alert: (\S+)/g)].map(([, name]) => name);
const external = {up: ['job', 'instance'], ALERTS: ['alertstate', 'alertname', 'pace', 'slo', 'severity']};
const recordedLabels = new Set(['slo', 'state', 'queue', 'kind', 'operation', 'outcome', 'instance']);

function checkQuery(expression, where) {
  for (const [, name, selector] of expression.matchAll(/([a-zA-Z_:][a-zA-Z0-9_:]*)\s*(\{[^}]*\})?/g)) {
    const known = metrics.has(name) || recorded.has(name) || name in external;
    if (!known) {
      assert.ok(!/^(fabric|http_server|slo|otelcol|tempo)[_:]/.test(name), `${where} uses the unknown series ${name}`);
      continue;
    }
    for (const [, label, operator, value] of (selector ?? '').matchAll(/(\w+)\s*(=~|!=|!~|=)\s*"([^"]*)"/g)) {
      const allowed = metrics.get(name);
      if (!allowed) {
        assert.ok(external[name]?.includes(label) ?? recordedLabels.has(label), `${where}: ${name} has no label ${label}`);
        continue;
      }
      assert.ok(label in allowed, `${where}: ${name} has no label ${label}`);
      const values = operator.includes('~') ? (label === 'http_route' ? [] : value.split('|')) : [value];
      for (const item of values) assert.ok(allowed[label].has(item), `${where}: ${name} never reports ${label}=${item}`);
    }
  }
}
for (const [, expression] of rules.matchAll(/expr: (?:\|\n)?((?:.+)(?:\n {10}.+)*)/g)) checkQuery(expression, 'a rule');

const anchors = (path) => new Set([...readFileSync(join(root, path), 'utf8').matchAll(/^#+ (.+)$/gm)]
  .map(([, heading]) => heading.toLowerCase().replace(/[^\w\- ]/g, '').replaceAll(' ', '-')));
function checkRunbook(target, where) {
  const [path, anchor] = target.split('#');
  assert.ok(existsSync(join(root, path)), `${where} links to the missing ${path}`);
  if (anchor) assert.ok(anchors(path).has(anchor), `${where} links to the missing section ${target}`);
}
const blocks = rules.split(/^ {6}- alert: /m).slice(1);
assert.equal(blocks.length, alerts.length);
for (const block of blocks) {
  const name = block.split('\n', 1)[0];
  assert.match(block, /severity: (info|warning|critical)/, name);
  assert.match(block, /summary: \S/, name);
  checkRunbook(/runbook: (\S+)/.exec(block)[1], name);
}
const ruleTests = read('prometheus', 'tests', 'alerts.yaml');
for (const name of new Set(alerts)) assert.ok(ruleTests.includes(name), `${name} has no rule test`);
assert.equal([...rules.matchAll(/receivers:|webhook|email|slack|smtp/gi)].length, 0);

// Dashboards.
const uids = new Set();
const queries = [];
const datasources = read('grafana', 'provisioning', 'datasources', 'fabric.yaml');
const repository = 'https://github.com/kris7011/azure-platform-fabric/blob/main/';
const files = readdirSync(join(folder, 'grafana', 'dashboards')).sort();
assert.deepEqual(files, ['durable-execution.json', 'governance-operations.json', 'platform-overview.json', 'slo-recovery.json']);
for (const name of files) {
  const board = JSON.parse(read('grafana', 'dashboards', name));
  assert.match(board.uid, /^fabric-[a-z]+$/);
  assert.ok(!uids.has(board.uid) && board.title && board.description && board.editable === false, name);
  uids.add(board.uid);
  const panels = board.panels.filter(panel => panel.type !== 'row');
  assert.equal(new Set(board.panels.map(panel => panel.id)).size, board.panels.length);
  for (const link of [...board.links, ...panels.flatMap(panel => panel.links ?? [])]) {
    assert.ok(link.url.startsWith(repository), link.url);
    checkRunbook(link.url.slice(repository.length), `${name}: ${link.title}`);
  }
  for (const panel of panels) {
    const where = `${name}: ${panel.title}`;
    assert.ok(panel.title && panel.description?.length > 20, `${where} needs a title and a description`);
    assert.ok(panel.fieldConfig.defaults.unit && panel.fieldConfig.defaults.noValue, `${where} needs a unit and a no-data text`);
    assert.doesNotMatch(panel.fieldConfig.defaults.noValue, /^(0|100|ok|healthy|up)/i, `${where} must not present absence as health`);
    assert.ok(panel.targets.length > 0);
    for (const target of panel.targets) {
      assert.ok(datasources.includes(`uid: ${target.datasource.uid}`), `${where} uses an unknown data source`);
      const expression = target.expr.replaceAll('$__range', '30m');
      checkQuery(expression, where);
      queries.push(expression);
    }
  }
}
for (const datasource of ['fabric-prometheus', 'fabric-tempo']) assert.match(datasources, new RegExp(`uid: ${datasource}`));
assert.doesNotMatch(datasources, /password|secureJsonData|basicAuth/i);

// The overlay publishes one loopback port and keeps ingestion on internal networks.
const ports = [...overlay.matchAll(/^\s+- "?([^"\n]*:\d+)"?$/gm)].map(([, port]) => port);
assert.deepEqual(ports, ['127.0.0.1:${GRAFANA_PORT:-3000}:3000']);
for (const network of ['ingest', 'telemetry']) assert.match(overlay, new RegExp(`^  ${network}:\\n    internal: true$`, 'm'));
assert.match(overlay, /GF_SECURITY_ADMIN_PASSWORD: \$\{GRAFANA_ADMIN_PASSWORD:\?/);
for (const text of [overlay, read('collector.yaml'), read('tempo.yaml'), read('prometheus', 'prometheus.yaml')]) {
  const hosts = [...text.matchAll(/(?:https?:\/\/|endpoint: |targets: \[)([a-z][a-z0-9.-]*)/g)].map(([, host]) => host);
  for (const host of hosts) assert.ok(['otel-collector', 'tempo', 'prometheus', 'localhost'].includes(host), `external host ${host}`);
}
assert.doesNotMatch(read('collector.yaml'), /\b(cors|headers|auth|baggage)\b/);
console.log(`Static checks passed: ${metrics.size} series names, at most ${series} series for one process, ${alerts.length} alerts, ${queries.length} dashboard queries.`);

const temporary = mkdtempSync(join(tmpdir(), 'fabric-observability-'));
try {
  docker(folder, null, image('otel/opentelemetry-collector'), 'validate', '--config', '/check/collector.yaml');
  console.log('Collector configuration passed.');
  docker(folder, null, image('grafana/tempo'), '-config.file=/check/tempo.yaml', '-config.verify=true');
  console.log('Tempo configuration passed.');
  promtool(folder, 'check', 'config', '--lint=all', '--lint-fatal', '/check/prometheus/prometheus.yaml');
  console.log(`Prometheus configuration passed with ${recorded.size} recorded names.`);
  // Wrapping the dashboard queries as rules makes promtool parse every one of them.
  mkdirSync(join(temporary, 'queries'));
  const wrapped = queries.map((expr, index) => ({record: `dashboard:query:${index}`, expr}));
  writeFileSync(join(temporary, 'queries', 'queries.yaml'), JSON.stringify({groups: [{name: 'dashboards', rules: wrapped}]}));
  promtool(join(temporary, 'queries'), 'check', 'rules', '/check/queries.yaml');
  console.log('Dashboard queries parsed.');
  promtool(folder, 'test', 'rules', '/check/prometheus/tests/slo.yaml', '/check/prometheus/tests/alerts.yaml');
  console.log('Recording and alert rule tests passed on synthetic series.');
} finally {
  rmSync(temporary, {recursive: true, force: true});
}
