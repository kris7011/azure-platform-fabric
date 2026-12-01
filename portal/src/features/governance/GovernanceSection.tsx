import { useQuery } from '@tanstack/react-query';
import { useApi, useSession } from '../../api/context';
import type { Evaluation, Finding } from '../../api/contracts';
import { Badge, SourceBadge, type Tone } from '../../components/Badge';
import { DataTable, Facts, Id, Time } from '../../components/data';
import { Pager, usePages } from '../../components/Pager';
import { Empty, Loaded } from '../../components/states';
import { AssistantPanel } from '../assistance/AssistantPanel';
import { useExecution } from '../workload/useExecution';

const outcomes: Record<Finding['outcome'], [Tone, string]> = {
  compliant: ['success', 'Compliant'],
  non_compliant: ['danger', 'Violated'],
  exempt: ['warning', 'Exempt'],
  not_applicable: ['neutral', 'Not applicable'],
  indeterminate: ['danger', 'Indeterminate'],
};

export function GovernanceSection({ name }: { name: string }) {
  const api = useApi();
  const { capabilities } = useSession();
  const pages = usePages<number>();
  const version = useExecution(name).data?.intent_version;
  const evaluations = useQuery({
    queryKey: ['evaluations', name, pages.cursor],
    queryFn: ({ signal }) => api.evaluations(name, pages.cursor, signal),
  });
  return (
    <section>
      <h2>Policy evaluations</h2>
      <p>The evaluator reads compiled artifacts offline. A compliant result is no statement about resources in Azure.</p>
      <p>
        Each evaluation is a record of one moment. The platform checks age, policy and exceptions again when an approval is
        issued and when it is used.
      </p>
      {capabilities.governance ? null : <Empty>Policy governance is not enforced on this instance.</Empty>}
      <Loaded query={evaluations} label="Loading evaluations">
        {({ items, next_after }) => (
          <>
            {items.length === 0 ? <Empty>No plan of this workload has been evaluated.</Empty> : null}
            {items.map(({ evaluation }) => (
              <EvaluationCard
                key={evaluation.id}
                name={name}
                evaluation={evaluation}
                superseded={version !== undefined && evaluation.stream_version < version}
              />
            ))}
            <Pager pages={pages} next={next_after} label="Evaluation" />
          </>
        )}
      </Loaded>
      <Exceptions name={name} />
    </section>
  );
}

function EvaluationCard({ name, evaluation, superseded }: { name: string; evaluation: Evaluation; superseded: boolean }) {
  return (
    <article className="card" aria-label={`Evaluation of version ${String(evaluation.stream_version)}`}>
      <h3>
        Version {evaluation.stream_version}{' '}
        {evaluation.decision === 'allowed' ? <Badge tone="success">Allowed</Badge> : <Badge tone="danger">Blocked</Badge>}{' '}
        <SourceBadge source={evaluation.provenance} />
        {superseded ? <>{' '}<Badge tone="warning">Superseded by a newer version</Badge></> : null}
      </h3>
      <Facts
        items={[
          ['Policy', `${evaluation.policy_name}, version ${String(evaluation.policy_version)}`],
          ['Evaluator version', evaluation.evaluator_version],
          ['Plan', <Id key="plan" value={evaluation.plan_id} />],
          ['Policy digest', <Id key="policy" value={evaluation.policy_digest} />],
          ['Evaluated', <Time key="time" ms={evaluation.evaluated_at_ms} />],
          ['Correlation ID', <Id key="correlation" value={evaluation.correlation_id} />],
        ]}
      />
      <details open={evaluation.decision === 'blocked'}>
        <summary>{evaluation.findings.length} findings</summary>
        <DataTable
          caption="Findings"
          rows={evaluation.findings.map((finding, index) => ({ ...finding, key: String(index) }))}
          rowKey={(finding) => finding.key}
          columns={[
            { header: 'Rule', cell: (finding) => finding.rule },
            { header: 'Effect', cell: (finding) => finding.effect },
            {
              header: 'Outcome',
              cell: (finding) => {
                const [tone, label] = outcomes[finding.outcome];
                return <Badge tone={tone}>{label}</Badge>;
              },
            },
            { header: 'Resource type', cell: (finding) => finding.resource_type },
            { header: 'Explanation', cell: (finding) => finding.explanation },
          ]}
        />
      </details>
      <AssistantPanel
        label="Explain these findings"
        task={{ task: 'explain_findings', workload: name, evaluation_id: evaluation.id }}
      />
    </article>
  );
}

const statuses = { requested: 'info', active: 'warning', rejected: 'neutral', revoked: 'neutral', expired: 'neutral' } as const;

function Exceptions({ name }: { name: string }) {
  const api = useApi();
  const pages = usePages<number>();
  const exceptions = useQuery({
    queryKey: ['exceptions', name, pages.cursor],
    queryFn: ({ signal }) => api.exceptions(name, pages.cursor, signal),
  });
  return (
    <section>
      <h2>Local exceptions</h2>
      <p>An exception covers one finding of one plan until it expires. It is no Azure Policy exemption.</p>
      <Loaded query={exceptions} label="Loading exceptions">
        {({ items, next_after }) => (
          <>
            {items.length === 0 ? (
              <Empty>No exception has been requested.</Empty>
            ) : (
              <DataTable
                caption="Exceptions"
                rows={items}
                rowKey={(row) => row.exception.id}
                columns={[
                  { header: 'Rule', cell: (row) => row.exception.rule },
                  { header: 'Status', cell: (row) => <Badge tone={statuses[row.status]}>{row.status}</Badge> },
                  { header: 'Justification', cell: (row) => row.exception.justification },
                  { header: 'Expires', cell: (row) => <Time ms={row.exception.expires_at_ms} /> },
                  { header: 'Plan', cell: (row) => <Id value={row.exception.plan_id} /> },
                ]}
              />
            )}
            <Pager pages={pages} next={next_after} label="Exception" />
          </>
        )}
      </Loaded>
    </section>
  );
}
