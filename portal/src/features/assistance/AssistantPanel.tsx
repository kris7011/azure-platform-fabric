import { useMutation } from '@tanstack/react-query';
import { useRef } from 'react';
import { useApi, useSession } from '../../api/context';
import type { Assistance } from '../../api/contracts';
import type { AssistanceTask } from '../../api/endpoints';
import { Badge } from '../../components/Badge';
import { ErrorNotice } from '../../components/states';

const degraded = {
  timeout: 'The model did not answer in time.',
  unavailable: 'The model could not be reached.',
  busy: 'The model is busy.',
  invalid_answer: 'The model answer failed validation and was discarded.',
} as const;

const kinds = { observation: 'Observation', risk: 'Risk', suggestion: 'Suggestion', next_step: 'Next step' } as const;

type Suggestion = NonNullable<Assistance['advice']['suggested_manifest']>;

interface Props {
  label: string;
  task: AssistanceTask;
  disabled?: boolean;
  /** Copies a suggestion into the editor. It is validated and submitted like any other draft. */
  onUseSuggestion?: (suggestion: Suggestion) => void;
}

/** Advice is text. It is rendered as text, and no part of it can act. */
export function AssistantPanel({ label, task, disabled = false, onUseSuggestion }: Props) {
  const api = useApi();
  const { capabilities } = useSession();
  const running = useRef<AbortController>(null);
  const ask = useMutation({
    mutationFn: () => {
      const controller = new AbortController();
      running.current = controller;
      return api.assist(task, controller.signal);
    },
  });
  if (capabilities.assistance === 'disabled') return null;
  const cancelled = ask.error?.name === 'AbortError';

  return (
    <section className="assistant" aria-label="Assistant">
      <div className="actions">
        <button type="button" disabled={disabled || ask.isPending} onClick={() => ask.mutate()}>
          {ask.isPending ? 'Reading records…' : label}
        </button>
        {ask.isPending ? (
          <button type="button" className="quiet" onClick={() => running.current?.abort()}>Cancel</button>
        ) : null}
        <span className="hint">
          {capabilities.assistance === 'model'
            ? 'Answered by a local model, with deterministic rules as the fallback.'
            : 'Answered by deterministic rules. No AI model is configured.'}
        </span>
      </div>
      {cancelled ? <p role="status">Cancelled.</p> : ask.error ? <ErrorNotice error={ask.error} /> : null}
      <div aria-live="polite">
        {ask.data ? <Advice result={ask.data} {...(onUseSuggestion ? { onUseSuggestion } : {})} /> : null}
      </div>
    </section>
  );
}

function Advice({ result, onUseSuggestion }: { result: Assistance; onUseSuggestion?: (suggestion: Suggestion) => void }) {
  const { advice, origin } = result;
  const suggestion = advice.suggested_manifest;
  return (
    <div className="card advice">
      <p>
        {origin === 'model' ? <Badge tone="warning">AI-generated</Badge> : <Badge>Deterministic rules</Badge>}{' '}
        <Badge>Advisory, not a platform result</Badge>
      </p>
      {result.degraded ? (
        <p className="notice warning">{degraded[result.degraded]} Deterministic rules answered instead.</p>
      ) : null}
      <p>{advice.summary}</p>
      <ul>
        {advice.points.map((point, index) => (
          <li key={index}><strong>{kinds[point.kind]}:</strong> {point.text}</li>
        ))}
      </ul>
      {suggestion && onUseSuggestion ? (
        <p>
          Suggested values: <code>{suggestion.name}</code>, <code>{suggestion.owner}</code>,{' '}
          <code>{suggestion.environment}</code>.{' '}
          <button type="button" onClick={() => onUseSuggestion(suggestion)}>Copy into the editor</button>
        </p>
      ) : null}
    </div>
  );
}
