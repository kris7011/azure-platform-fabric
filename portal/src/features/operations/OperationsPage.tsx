import { useQuery } from '@tanstack/react-query';
import { useApi } from '../../api/context';
import { Pager, usePages } from '../../components/Pager';
import { Empty, Loaded } from '../../components/states';
import { JobTable } from './JobTable';

export function OperationsPage() {
  const api = useApi();
  const pages = usePages<string>();
  const dead = useQuery({
    queryKey: ['dead-letters', pages.cursor],
    queryFn: ({ signal }) => api.deadLetters(pages.cursor, signal),
    refetchInterval: 10_000,
  });
  return (
    <section>
      <h1>Operations</h1>
      <h2>Dead letters</h2>
      <p>These jobs stopped after a permanent failure or their last attempt. They change only when an operator acts.</p>
      <Loaded query={dead} label="Loading dead letters">
        {({ jobs, next_after_id }) => (
          <>
            {jobs.length === 0 ? <Empty>No dead letters.</Empty> : <JobTable caption="Dead-lettered jobs" jobs={jobs} workload />}
            <Pager pages={pages} next={next_after_id} label="Dead letter" />
          </>
        )}
      </Loaded>
      <h2>Recovery</h2>
      <p>
        Requeue and reconciliation are local administrative commands with database access. The API has no route for them,
        so neither this portal nor the assistant can run them.
      </p>
      <pre>{'docker compose run --rm --no-deps worker requeue <job-id>\ndocker compose run --rm --no-deps worker reconcile'}</pre>
      <p>
        <a href="https://github.com/kris7011/azure-platform-fabric/blob/main/docs/runbooks/dead-letter-recovery.md" rel="noreferrer">Dead-letter runbook</a>
        {' · '}
        <a href="https://github.com/kris7011/azure-platform-fabric/blob/main/docs/runbooks/worker-recovery.md" rel="noreferrer">Worker runbook</a>
      </p>
    </section>
  );
}
