import { parse } from 'yaml';
import { describe, expect, it } from 'vitest';
import { changes, fromManifest, inspect, toYaml } from './draft';
import { examples } from './examples';

const valid = examples[0]?.text ?? '';
const messages = (text: string) => inspect(text).hints.map((hint) => hint.message);

describe('editor hints', () => {
  it('finds nothing in the valid examples and the planted error in the invalid one', () => {
    expect(messages(valid)).toEqual([]);
    expect(messages(examples[1]?.text ?? '')).toEqual([]);
    const [hint] = inspect(examples[2]?.text ?? '').hints;
    expect(hint?.line).toBe(6);
    expect(hint?.message).toMatch(/unique/i);
  });

  it.each([
    ['apiVersion: [', /./],
    ['- a', /one mapping/],
    ['', /one mapping/],
    [valid.replace('owner:', 'team:'), /team is not a field of metadata/],
    [valid.replace(/ {2}environment.*\n/, '  region: x\n'), /spec.environment is missing/],
    [valid.replace('kind: Workload\n', ''), /kind is missing/],
    [`${valid}extra: 1\n`, /extra is not a field of the manifest/],
    ['metadata: text', /metadata must be a mapping/],
  ])('explains %j', (text, expected) => {
    expect(messages(text).join('\n')).toMatch(expected);
  });

  it('does not parse text above the limit of the API', () => {
    const draft = inspect('a'.repeat(4097));
    expect(draft.fields).toBeNull();
    expect(draft.hints[0]?.message).toMatch(/larger than 4096 bytes/);
  });

  it('stays fast on nested aliases', () => {
    let bomb = 'a0: &a0 [x, x, x, x, x, x, x, x, x]\n';
    for (let level = 1; level < 40; level += 1) {
      const alias = `*a${String(level - 1)}`;
      bomb += `a${String(level)}: &a${String(level)} [${Array(8).fill(alias).join(', ')}]\n`;
    }
    const start = performance.now();
    expect(inspect(bomb).hints.length).toBeGreaterThan(0);
    expect(performance.now() - start).toBeLessThan(1_000);
  });

  it('ignores prototype names', () => {
    expect(messages('__proto__: {polluted: yes}\nconstructor: x').join()).toMatch(/__proto__ is not a field/);
    expect(({} as Record<string, unknown>)['polluted']).toBeUndefined();
  });
});

describe('generated manifests', () => {
  it.each(['ledger-team', 'null', 'true', '123', 'a: b', '"', '# x', '1e3', '-'])('reads %j back unchanged', (owner) => {
    const read = parse(toYaml({ name: 'ledger', owner, environment: 'staging' })) as { metadata: { owner: unknown } };
    expect(read.metadata.owner).toBe(owner);
  });

  it('compares recorded and validated values', () => {
    const before = { apiVersion: 'platform.fabric/v1', kind: 'Workload', metadata: { name: 'ledger', owner: 'a' }, spec: { environment: 'staging' as const } };
    const after = { ...before, spec: { environment: 'production' as const } };
    expect(changes(before, after)).toEqual([{ field: 'Environment', before: 'staging', after: 'production' }]);
    expect(changes(before, before)).toEqual([]);
    expect(changes(null, after)).toHaveLength(3);
    expect(inspect(fromManifest(after)).fields).toEqual({ name: 'ledger', owner: 'a', environment: 'production' });
  });
});
