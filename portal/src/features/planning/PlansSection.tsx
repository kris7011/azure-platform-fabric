import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query';
import { useState } from 'react';
import { useApi, useSession } from '../../api/context';
import type { Plan } from '../../api/contracts';
import { StageBadge } from '../../components/Badge';
import { ConfirmDialog } from '../../components/ConfirmDialog';
import { Facts, Id, Time } from '../../components/data';
import { Pager, usePages } from '../../components/Pager';
import { Empty, ErrorNotice, Loaded } from '../../components/states';
import { AssistantPanel } from '../assistance/AssistantPanel';
import { useExecution } from '../workload/useExecution';

export function PlansSection({ name }: { name: string }) {
  const api = useApi();
  const session = useSession();
  const queries = useQueryClient();
  const pages = usePages<number>();
  const [confirming, setConfirming] = useState(false);
  const execution = useExecution(name);
  const enabled = session.capabilities.azure_planning;
  const plans = useQuery({
    queryKey: ['plans', name, pages.cursor],
    queryFn: ({ signal }) => api.plans(name, pages.cursor, signal),
    enabled,
  });
  const version = execution.data?.intent_version;
  const create = useMutation({
    mutationFn: (streamVersion: number) => api.createPlan(name, streamVersion),
    onSuccess: () => queries.invalidateQueries({ queryKey: ['plans', name] }),
    onSettled: () => setConfirming(false),
  });

  if (!enabled) return <Empty>Offline Azure planning is not configured on this instance.</Empty>;
  return (
    <section>
      <div className="heading">
        <h2>Infrastructure plans</h2>
        {session.can('planner') && version !== undefined ? (
          <button type="button" className="primary" onClick={() => setConfirming(true)}>Plan version {version}…</button>
        ) : null}
      </div>
      <p>A plan seals compiled Bicep and exact parameters for one version. It was never sent to Azure.</p>
      {create.error ? <ErrorNotice error={create.error} /> : null}
      <Loaded query={plans} label="Loading plans">
        {({ items, next_after }) => (
          <>
            {items.length === 0 ? <Empty>No plan has been created for this workload.</Empty> : null}
            {items.map((plan) => <PlanCard key={plan.id} name={name} plan={plan} current={plan.content.stream_version === version} />)}
            <Pager pages={pages} next={next_after} label="Plan" />
          </>
        )}
      </Loaded>
      {confirming && version !== undefined ? (
        <ConfirmDialog
          title={`Create an offline plan for version ${String(version)}?`}
          confirm="Create plan"
          busy={create.isPending}
          onCancel={() => setConfirming(false)}
          onConfirm={() => create.mutate(version)}
        >
          <p>The plan is recorded as evidence. It needs a completed local execution of this version and deploys nothing.</p>
        </ConfirmDialog>
      ) : null}
    </section>
  );
}

function PlanCard({ name, plan, current }: { name: string; plan: Plan; current: boolean }) {
  const api = useApi();
  const session = useSession();
  const queries = useQueryClient();
  const { content } = plan;
  const [confirming, setConfirming] = useState(false);
  const evaluate = useMutation({
    mutationFn: () => api.evaluatePlan(name, plan.id),
    onSuccess: () => queries.invalidateQueries({ queryKey: ['evaluations', name] }),
    onSettled: () => setConfirming(false),
  });
  return (
    <article className="card" aria-label={`Plan for version ${String(content.stream_version)}`}>
      <h3>
        Version {content.stream_version} <StageBadge stage="planned" /> <StageBadge stage="not_deployed" />
        {current ? null : <span className="hint"> Superseded by a newer version</span>}
      </h3>
      <Facts
        items={[
          ['Plan', <Id key="id" value={plan.id} />],
          ['Landing zone', content.environment],
          ['Region', content.region],
          ['Network', `${content.network.address} (workloads ${content.network.workloads}, private endpoints ${content.network.private_endpoints})`],
          ['Deployment scope', <code key="scope" className="id">{content.deployment_scope}</code>],
          ['Cost allocation', content.cost_allocation ?? 'Not part of this contract version'],
          ['Contract', content.contract],
          ['Template digest', <Id key="template" value={content.template_digest} />],
          ['Parameter digest', <Id key="parameter" value={content.parameter_digest} />],
          ['Local receipt', <Id key="receipt" value={content.receipt_job_id} />],
          ['Created', <Time key="created" ms={plan.created_at_ms} />],
        ]}
      />
      <details>
        <summary>Sealed parameters</summary>
        <pre>{pretty(plan.parameters_json)}</pre>
      </details>
      <div className="actions">
        {session.can('policy_evaluator') && session.capabilities.governance ? (
          <button type="button" onClick={() => setConfirming(true)}>Evaluate against policy…</button>
        ) : null}
      </div>
      {evaluate.error ? <ErrorNotice error={evaluate.error} /> : null}
      {evaluate.data ? (
        <p role="status" className={`notice ${evaluate.data.data.decision === 'allowed' ? 'success' : 'warning'}`}>
          Offline evaluation recorded: {evaluate.data.data.decision}. See the Governance section for its findings.
        </p>
      ) : null}
      <AssistantPanel label="Explain this plan" task={{ task: 'explain_plan', workload: name, plan_id: plan.id }} />
      {confirming ? (
        <ConfirmDialog
          title="Evaluate this plan?"
          confirm="Evaluate"
          busy={evaluate.isPending}
          onCancel={() => setConfirming(false)}
          onConfirm={() => evaluate.mutate()}
        >
          <p>The result is recorded as offline evidence. It approves nothing and says nothing about deployed resources.</p>
        </ConfirmDialog>
      ) : null}
    </article>
  );
}

function pretty(json: string): string {
  try {
    return JSON.stringify(JSON.parse(json), null, 2);
  } catch {
    return json;
  }
}
