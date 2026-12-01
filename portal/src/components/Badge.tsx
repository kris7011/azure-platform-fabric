import type { ReactNode } from 'react';
import type { ExecutionState, SourceClass } from '../api/contracts';

export type Tone = 'neutral' | 'info' | 'success' | 'warning' | 'danger';

/** The text carries the meaning. The color repeats it. */
export function Badge({ tone = 'neutral', children }: { tone?: Tone; children: ReactNode }) {
  return <span className={`badge ${tone}`}>{children}</span>;
}

const states: Record<ExecutionState, [Tone, string]> = {
  no_execution: ['neutral', 'No execution'],
  accepted: ['info', 'Accepted'],
  pending: ['info', 'Pending'],
  running: ['info', 'Running'],
  retry_scheduled: ['warning', 'Retry scheduled'],
  succeeded: ['success', 'Succeeded'],
  dead_lettered: ['danger', 'Dead letter'],
};

export function StateBadge({ state }: { state: ExecutionState }) {
  const [tone, label] = states[state];
  return <Badge tone={tone}>{label}</Badge>;
}

const sources: Record<SourceClass, [Tone, string]> = {
  local_observed: ['info', 'Observed locally'],
  offline_evaluation: ['neutral', 'Offline evaluation'],
  synthetic_fixture: ['warning', 'Synthetic data'],
  provider_observed: ['success', 'Observed in Azure'],
};

export function SourceBadge({ source }: { source: SourceClass }) {
  const [tone, label] = sources[source];
  return <Badge tone={tone}>{label}</Badge>;
}

export type Stage = 'planned' | 'validated' | 'simulated' | 'not_deployed';

const stages: Record<Stage, [Tone, string]> = {
  planned: ['info', 'Planned'],
  validated: ['info', 'Validated locally'],
  simulated: ['warning', 'Simulated locally'],
  not_deployed: ['neutral', 'Not deployed'],
};

/** How far a piece of infrastructure has come. The platform has no stage for deployed resources. */
export function StageBadge({ stage }: { stage: Stage }) {
  const [tone, label] = stages[stage];
  return <Badge tone={tone}>{label}</Badge>;
}
