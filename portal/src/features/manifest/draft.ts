// Help while writing. The API decides what is valid, and nothing here may be shown as its verdict.
import { isMap, isScalar, LineCounter, parseDocument, type Document, type YAMLMap } from 'yaml';
import type { Manifest } from '../../api/contracts';

/** The API's own limit. Larger text is not parsed here either. */
export const MAX_BYTES = 4096;

export interface Hint {
  line: number;
  message: string;
}

export interface Draft {
  hints: Hint[];
  /** Field values for the preview, as far as the text has them. */
  fields: { name: string; owner: string; environment: string } | null;
}

const known: Record<string, string[]> = {
  '': ['apiVersion', 'kind', 'metadata', 'spec'],
  metadata: ['name', 'owner'],
  spec: ['environment'],
};

export function byteLength(text: string): number {
  return new TextEncoder().encode(text).length;
}

export function inspect(text: string): Draft {
  if (byteLength(text) > MAX_BYTES) {
    return { hints: [{ line: 1, message: `The document is larger than ${MAX_BYTES} bytes.` }], fields: null };
  }
  const lines = new LineCounter();
  // The document is read as a tree. Aliases stay nodes, so nested references cannot expand.
  const document = parseDocument(text, { lineCounter: lines, uniqueKeys: true, schema: 'failsafe' });
  const at = (offset: number) => Math.max(1, lines.linePos(offset).line);
  const hints: Hint[] = document.errors.map((error) => ({ line: at(error.pos[0]), message: error.message.split(' at line')[0] ?? 'Invalid YAML.' }));
  if (hints.length > 0) return { hints, fields: null };
  if (!isMap(document.contents)) {
    return { hints: [{ line: 1, message: 'Write one mapping with apiVersion, kind, metadata and spec.' }], fields: null };
  }
  const root = document.contents;
  checkKeys(root, '', at, hints);
  for (const section of ['metadata', 'spec']) {
    const node = root.get(section, true) as unknown;
    if (isMap(node)) checkKeys(node, section, at, hints);
    else if (node !== undefined) hints.push({ line: 1, message: `${section} must be a mapping.` });
  }
  return { hints, fields: read(document) };
}

function checkKeys(map: YAMLMap, section: string, at: (offset: number) => number, hints: Hint[]) {
  const expected = known[section] ?? [];
  const found = new Set<string>();
  for (const { key } of map.items) {
    if (!isScalar(key)) continue;
    const name = String(key.value);
    found.add(name);
    if (!expected.includes(name)) {
      hints.push({ line: at(key.range?.[0] ?? 0), message: `${name} is not a field of ${section || 'the manifest'}.` });
    }
  }
  for (const name of expected) {
    if (!found.has(name)) {
      hints.push({ line: at(map.range?.[0] ?? 0), message: `${section ? `${section}.` : ''}${name} is missing.` });
    }
  }
}

function read(document: Document): Draft['fields'] {
  const value = (...path: string[]): string => {
    const found: unknown = document.getIn(path);
    return typeof found === 'string' ? found : '';
  };
  return { name: value('metadata', 'name'), owner: value('metadata', 'owner'), environment: value('spec', 'environment') };
}

/** Every value is quoted, so the text reads back as exactly these values. */
export function toYaml({ name, owner, environment }: { name: string; owner: string; environment: string }): string {
  return [
    'apiVersion: platform.fabric/v1',
    'kind: Workload',
    'metadata:',
    `  name: ${plain(name)}`,
    `  owner: ${plain(owner)}`,
    'spec:',
    `  environment: ${plain(environment)}`,
    '',
  ].join('\n');
}

function plain(value: string): string {
  return /^[a-z][a-z0-9-]*$/.test(value) && !['null', 'true', 'false', 'yes', 'no', 'on', 'off'].includes(value)
    ? value
    : JSON.stringify(value);
}

export function fromManifest(manifest: Manifest): string {
  return toYaml({ ...manifest.metadata, environment: manifest.spec.environment });
}

export interface Change {
  field: string;
  before: string;
  after: string;
}

/** Compares what is recorded with what the API understood, and never with the raw text. */
export function changes(before: Manifest | null, after: Manifest): Change[] {
  const rows: [string, (manifest: Manifest) => string][] = [
    ['Name', (manifest) => manifest.metadata.name],
    ['Owner', (manifest) => manifest.metadata.owner],
    ['Environment', (manifest) => manifest.spec.environment],
  ];
  return rows
    .map(([field, value]) => ({ field, before: before ? value(before) : '–', after: value(after) }))
    .filter((row) => row.before !== row.after);
}
