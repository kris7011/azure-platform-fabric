import { useQuery } from '@tanstack/react-query';
import { useApi } from '../../api/context';
import { StateBadge } from '../../components/Badge';
import { Facts } from '../../components/data';
import { Pager, usePages } from '../../components/Pager';
import { Empty, Loaded } from '../../components/states';
import { AssistantPanel } from '../assistance/AssistantPanel';
import { JobTable } from '../operations/JobTable';
import { useExecution } from './useExecution';

export function ExecutionSection({ name }: { name: string }) {
  const api = useApi();
  const pages = usePages<number>();
  const execution = useExecution(name);
  const jobs = useQuery({
    queryKey: ['jobs', name, pages.cursor, execution.data?.state, execution.data?.intent_version],
    queryFn: ({ signal }) => api.jobs(name, pages.cursor, signal),
  });
  return (
    <section>
      <h2>Execution</h2>
      <Loaded query={execution} label="Loading execution">
        {(data) => (
          <Facts
            items={[
              ['State', <StateBadge key="state" state={data.state} />],
              ['Intent version', data.intent_version],
              ['Desired version', data.desired_state?.stream_version ?? '–'],
            ]}
          />
        )}
      </Loaded>
      <AssistantPanel
        key={`${name}-${execution.data?.state ?? ''}`}
        label="Explain this execution"
        task={{ task: 'explain_execution', workload: name }}
      />
      <h3>Jobs</h3>
      <Loaded query={jobs} label="Loading jobs">
        {({ jobs: rows, next_after_version }) => (
          <>
            {rows.length === 0 ? <Empty>No job exists for this workload.</Empty> : <JobTable caption="Jobs in version order" jobs={rows} />}
            <Pager pages={pages} next={next_after_version} label="Job" />
          </>
        )}
      </Loaded>
    </section>
  );
}
