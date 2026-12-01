import { useQuery } from '@tanstack/react-query';
import { Link } from 'react-router';
import { ApiFailure } from '../../api/client';
import { useApi } from '../../api/context';
import { Badge, StageBadge, StateBadge } from '../../components/Badge';
import { Facts } from '../../components/data';
import { Empty, ErrorNotice, Loaded } from '../../components/states';
import { useExecution } from './useExecution';

/** Intent is what the team declared. Desired state is what the worker last applied locally. */
export function OverviewSection({ name }: { name: string }) {
  const api = useApi();
  const manifest = useQuery({
    queryKey: ['manifest', name],
    queryFn: ({ signal }) => api.manifest(name, signal),
  });
  const execution = useExecution(name);
  const undeclared = manifest.error instanceof ApiFailure && manifest.error.code === 'manifest_not_found';

  return (
    <div className="columns">
      <section className="card">
        <h2>Declared intent</h2>
        {undeclared ? (
          <Empty>No manifest yet. <Link to={`/workloads/${name}/manifest`}>Attach one</Link> to declare intent.</Empty>
        ) : manifest.error ? (
          <ErrorNotice error={manifest.error} onRetry={() => void manifest.refetch()} />
        ) : manifest.data ? (
          <Facts
            items={[
              ['Version', manifest.data.stream_version],
              ['Owner', manifest.data.manifest.metadata.owner],
              ['Environment', manifest.data.manifest.spec.environment],
            ]}
          />
        ) : null}
      </section>
      <section className="card">
        <h2>Local desired state</h2>
        <Loaded query={execution} label="Loading execution">
          {(data) => (
            <>
              <p><StateBadge state={data.state} /> <StageBadge stage="simulated" /></p>
              {data.desired_state ? (
                <Facts
                  items={[
                    ['Version', data.desired_state.stream_version],
                    ['Owner', data.desired_state.owner],
                    ['Environment', data.desired_state.environment],
                    [
                      'Reconciliation',
                      data.desired_state.stream_version === data.intent_version ? (
                        <Badge tone="success">Matches intent</Badge>
                      ) : (
                        <Badge tone="warning">Behind intent version {data.intent_version}</Badge>
                      ),
                    ],
                  ]}
                />
              ) : (
                <Empty>The worker has not applied anything yet.</Empty>
              )}
            </>
          )}
        </Loaded>
      </section>
      <section className="card">
        <h2>Azure</h2>
        <p><StageBadge stage="not_deployed" /></p>
        <p>This platform plans and evaluates infrastructure offline. It has no provider connection and deploys nothing.</p>
      </section>
    </div>
  );
}
