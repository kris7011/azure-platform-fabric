import { useQuery } from '@tanstack/react-query';
import { Link, useParams } from 'react-router';
import { useApi } from '../../api/context';
import { Badge, StateBadge } from '../../components/Badge';
import { DataTable, Facts, Id, Time } from '../../components/data';
import { Pager, usePages } from '../../components/Pager';
import { Empty, Loaded } from '../../components/states';

const outcomes = { running: 'info', retry_scheduled: 'warning', succeeded: 'success', dead_lettered: 'danger' } as const;

export function JobPage() {
  const { id = '' } = useParams();
  const api = useApi();
  const pages = usePages<number>();
  const job = useQuery({
    queryKey: ['job', id],
    queryFn: ({ signal }) => api.job(id, signal),
    refetchInterval: ({ state }) => (state.data?.completed_at_ms == null ? 2_000 : 15_000),
  });
  const attempts = useQuery({
    queryKey: ['attempts', id, pages.cursor, job.data?.attempt_count, job.data?.state],
    queryFn: ({ signal }) => api.attempts(id, pages.cursor, signal),
  });
  return (
    <section>
      <h1>Execution job</h1>
      <Loaded query={job} label="Loading job">
        {(data) => (
          <Facts
            items={[
              ['Job', <Id key="job" value={data.job_id} />],
              ['Workload', <Link key="workload" to={`/workloads/${data.stream_id}/execution`}>{data.stream_id}</Link>],
              ['Intent version', data.stream_version],
              ['State', <StateBadge key="state" state={data.state} />],
              ['Handler', data.handler],
              ['Attempts', `${data.attempt_count} of ${data.attempt_limit}`],
              ['Failure', data.error_class ?? '–'],
              ['Result', data.result ? `${data.result.disposition}: ${data.result.owner}, ${data.result.environment}` : '–'],
              ['Lease until', <Time key="lease" ms={data.lease?.expires_at_ms ?? null} />],
              ['Next attempt after', <Time key="eligible" ms={data.state === 'retry_scheduled' ? data.eligible_at_ms : null} />],
              ['Created', <Time key="created" ms={data.created_at_ms} />],
              ['Completed', <Time key="completed" ms={data.completed_at_ms} />],
              ['Source event', <Id key="event" value={data.source_event_id} />],
              ['Command ID', <Id key="command" value={data.command_id} />],
              ['Correlation ID', <Id key="correlation" value={data.correlation_id} />],
            ]}
          />
        )}
      </Loaded>
      <h2>Attempts</h2>
      <Loaded query={attempts} label="Loading attempts">
        {({ attempts: rows, next_after_generation }) => (
          <>
            {rows.length === 0 ? (
              <Empty>No worker has attempted this job.</Empty>
            ) : (
              <DataTable
                caption="Attempts in order"
                rows={rows}
                rowKey={(row) => String(row.generation)}
                columns={[
                  { header: 'Attempt', numeric: true, cell: (row) => row.generation },
                  {
                    header: 'Outcome',
                    cell: (row) => (
                      <Badge tone={row.outcome in outcomes ? outcomes[row.outcome as keyof typeof outcomes] : 'neutral'}>
                        {row.outcome.replaceAll('_', ' ')}
                      </Badge>
                    ),
                  },
                  { header: 'Failure', cell: (row) => row.error_class ?? '–' },
                  { header: 'Worker', cell: (row) => <Id value={row.worker_id} /> },
                  { header: 'Started', cell: (row) => <Time ms={row.started_at_ms} /> },
                  { header: 'Ended', cell: (row) => <Time ms={row.ended_at_ms} /> },
                ]}
              />
            )}
            <Pager pages={pages} next={next_after_generation} label="Attempt" />
          </>
        )}
      </Loaded>
    </section>
  );
}
