// Verifies an evidence export without the platform: node scripts/verify-evidence.mjs export.jsonl
import assert from 'node:assert/strict';
import { createHash } from 'node:crypto';
import { readFileSync } from 'node:fs';
import { pathToFileURL } from 'node:url';

const schema = 'platform.fabric/evidence/v1';
const sha256 = (text) => createHash('sha256').update(text, 'utf8').digest('hex');
const tuple = (...values) => sha256(JSON.stringify(values));

export function verifyEvidence(document) {
  const lines = document.replace(/\n+$/, '').split('\n');
  const trailer = JSON.parse(lines.at(-1));
  const body = lines.slice(0, -1);
  assert.equal(trailer.export_digest, sha256(`${body.join('\n')}\n`), 'export digest');
  const header = JSON.parse(body[0]);
  assert.equal(header.schema, 'platform.fabric/evidence-export/v1');
  const entries = body.slice(1).map((line) => JSON.parse(line));
  assert.equal(trailer.entries, entries.length, 'entry count');
  let previous = 0;
  for (const {sequence, evidence: e} of entries) {
    assert.ok(sequence > previous && sequence <= header.through_sequence, 'sequence order');
    previous = sequence;
    assert.equal(e.schema, schema);
    assert.equal(e.evidence_id, tuple(schema, e.kind, e.source_id), 'evidence identity');
    assert.equal(e.content_digest, sha256(e.content), 'content digest');
    assert.equal(e.record_digest, tuple(e.schema, e.evidence_id, e.kind, e.source_id, e.source_class, e.workload,
      e.team, e.stream_version, e.actor, e.occurred_at_ms, e.correlation_id, e.content_digest), 'record digest');
    assert.ok(['local_observed', 'offline_evaluation', 'synthetic_fixture'].includes(e.source_class), 'source class');
  }
  return {header, entries};
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  const {header, entries} = verifyEvidence(readFileSync(process.argv[2], 'utf8'));
  console.log(`Verified ${entries.length} evidence records through sequence ${header.through_sequence}.`);
}
