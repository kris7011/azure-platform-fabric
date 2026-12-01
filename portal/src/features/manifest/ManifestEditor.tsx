import { useMutation } from '@tanstack/react-query';
import { useDeferredValue, useId, useMemo, useRef, useState } from 'react';
import { ApiFailure, newId, type Reply } from '../../api/client';
import { useApi, useSession } from '../../api/context';
import type { Manifest, RecordedManifest } from '../../api/contracts';
import type { Command } from '../../api/endpoints';
import { Badge } from '../../components/Badge';
import { ConfirmDialog } from '../../components/ConfirmDialog';
import { DataTable } from '../../components/data';
import { ErrorNotice } from '../../components/states';
import { AssistantPanel } from '../assistance/AssistantPanel';
import { byteLength, changes, inspect, MAX_BYTES, toYaml } from './draft';
import { examples } from './examples';

interface Props {
  initial: string;
  /** The recorded manifest that this draft replaces, if there is one. */
  recorded: Manifest | null;
  send: (command: Command) => Promise<Reply<RecordedManifest>>;
  onRecorded: (result: Reply<RecordedManifest>) => void;
  /** Replaces the base of the draft after someone else changed the workload. */
  onReload?: () => void;
}

/**
 * Draft, server validation, preview, confirmation, submission. The command ID belongs to the text that was
 * confirmed. A retry sends the same ID, so an answer that was lost cannot become a second event.
 */
export function ManifestEditor({ initial, recorded, send, onRecorded, onReload }: Props) {
  const api = useApi();
  const session = useSession();
  const id = useId();
  const [text, setText] = useState(initial);
  const deferred = useDeferredValue(text);
  const draft = useMemo(() => inspect(deferred), [deferred]);
  const area = useRef<HTMLTextAreaElement>(null);
  // A reset does not stop a request, so its answer can arrive after the text has changed.
  const latest = useRef(initial);
  const [preview, setPreview] = useState<{ command: Command; manifest: Manifest } | null>(null);
  const [confirming, setConfirming] = useState(false);

  const validate = useMutation({
    mutationFn: (yaml: string) => api.validate(yaml),
    onSuccess: ({ data }, yaml) => {
      if (yaml === latest.current) setPreview({ command: { id: newId(), yaml }, manifest: data.manifest });
    },
  });
  const submit = useMutation({
    mutationFn: (command: Command) => send(command),
    onSuccess: (result) => {
      setConfirming(false);
      setPreview(null);
      onRecorded(result);
    },
    onError: () => setConfirming(false),
  });

  const edit = (value: string) => {
    latest.current = value;
    setText(value);
    setPreview(null);
    validate.reset();
    submit.reset();
  };
  const bytes = byteLength(text);
  const rows = preview ? changes(recorded, preview.manifest) : [];
  const stale = submit.error instanceof ApiFailure && submit.error.code === 'stale_stream_version';
  const unknown = submit.error instanceof ApiFailure && submit.error.outcomeUnknown;

  return (
    <div className="editor">
      <div className="filter">
        <label>
          Start from an example
          <select
            value=""
            onChange={(event) => {
              const example = examples[Number(event.target.value)];
              if (example) edit(example.text);
            }}
          >
            <option value="" disabled>Choose…</option>
            {examples.map((example, index) => <option key={example.label} value={index}>{example.label}</option>)}
          </select>
        </label>
      </div>

      <label htmlFor={id}>Manifest (YAML)</label>
      <div className="code">
        <div className="gutter" aria-hidden="true">
          {text.split('\n').map((_, index) => <span key={index}>{index + 1}</span>)}
        </div>
        <textarea
          id={id}
          ref={area}
          value={text}
          rows={Math.max(12, text.split('\n').length + 1)}
          wrap="off"
          spellCheck={false}
          autoCapitalize="off"
          autoComplete="off"
          aria-describedby={`${id}-hints`}
          aria-invalid={draft.hints.length > 0}
          onChange={(event) => edit(event.target.value)}
        />
      </div>
      <p className="hint">{bytes} of {MAX_BYTES} bytes</p>

      <section id={`${id}-hints`} aria-label="Editor hints" aria-live="polite" className="hints">
        {draft.hints.length === 0 ? (
          <p className="hint">The editor found no problem. The platform has not checked this draft.</p>
        ) : (
          <ul>
            {draft.hints.slice(0, 8).map((hint, index) => (
              <li key={index}>
                <button
                  type="button"
                  className="link"
                  onClick={() => {
                    const before = text.split('\n').slice(0, hint.line - 1).join('\n');
                    const start = before.length + (hint.line > 1 ? 1 : 0);
                    area.current?.focus();
                    area.current?.setSelectionRange(start, start);
                  }}
                >
                  Line {hint.line}
                </button>{' '}
                {hint.message}
              </li>
            ))}
          </ul>
        )}
      </section>

      <div className="actions">
        <button
          type="button"
          className="primary"
          disabled={validate.isPending || text.trim() === ''}
          onClick={() => {
            submit.reset();
            validate.mutate(text);
          }}
        >
          {validate.isPending ? 'Validating…' : 'Validate with the platform'}
        </button>
      </div>
      {validate.error ? <ErrorNotice error={validate.error} /> : null}

      {preview ? (
        <section className="card" aria-label="Preview">
          <h3>Preview <Badge tone="success">Schema accepted by the platform</Badge></h3>
          <p>Nothing is recorded yet. Ownership, name and version are decided when you submit.</p>
          {rows.length === 0 ? (
            <p>The draft equals the recorded manifest. Submitting it adds an event without a change.</p>
          ) : (
            <DataTable
              caption={recorded ? 'Changes to the recorded manifest' : 'Values of the new workload'}
              rows={rows}
              rowKey={(row) => row.field}
              columns={[
                { header: 'Field', cell: (row) => row.field },
                { header: 'Recorded', cell: (row) => row.before },
                { header: 'Draft', cell: (row) => row.after },
              ]}
            />
          )}
          {session.can('contributor') ? (
            <button type="button" className="primary" onClick={() => setConfirming(true)} disabled={submit.isPending}>
              {unknown ? 'Retry submission…' : 'Submit…'}
            </button>
          ) : (
            <p>Your identity cannot submit manifests.</p>
          )}
        </section>
      ) : null}

      {unknown ? (
        <p role="alert" className="notice warning">
          The result is unknown, because no usable answer arrived. A retry sends the same command ID, so the platform
          records the change at most once.
        </p>
      ) : null}
      {submit.error ? <ErrorNotice error={submit.error} /> : null}
      {stale && onReload ? (
        <p className="notice warning">
          Someone else changed this workload after you opened it.{' '}
          <button type="button" onClick={onReload}>Load the current version</button>
        </p>
      ) : null}

      <AssistantPanel
        key={deferred}
        label="Review this draft"
        task={{ task: 'review_manifest', manifest: deferred }}
        disabled={deferred.trim() === '' || bytes > MAX_BYTES}
        onUseSuggestion={(suggestion) => edit(toYaml(suggestion))}
      />

      {confirming && preview ? (
        <ConfirmDialog
          title={recorded ? 'Update this workload?' : 'Create this workload?'}
          confirm="Submit manifest"
          busy={submit.isPending}
          onCancel={() => setConfirming(false)}
          onConfirm={() => submit.mutate(preview.command)}
        >
          <p>
            <strong>{preview.manifest.metadata.name}</strong>, owned by {preview.manifest.metadata.owner}, in{' '}
            {preview.manifest.spec.environment}.
          </p>
          <p>The platform records an immutable event and queues a local execution. It deploys nothing to Azure.</p>
        </ConfirmDialog>
      ) : null}
    </div>
  );
}
