import { useQuery } from '@tanstack/react-query';
import { useApi } from '../../api/context';
import { DataTable, Id, Time } from '../../components/data';
import { Pager, usePages } from '../../components/Pager';
import { Empty, Loaded } from '../../components/states';

const labels: Record<string, string> = {
  WorkloadRegistered: 'Registered',
  WorkloadManifestSubmitted: 'Manifest submitted',
  WorkloadManifestUpdated: 'Manifest updated',
};

export function HistorySection({ name }: { name: string }) {
  const api = useApi();
  const pages = usePages<number>();
  const history = useQuery({
    queryKey: ['history', name, pages.cursor],
    queryFn: ({ signal }) => api.history(name, pages.cursor, signal),
  });
  return (
    <section>
      <h2>Event history</h2>
      <p>Events are immutable. Every manifest version is one event.</p>
      <Loaded query={history} label="Loading history">
        {({ events, next_after_version }) => (
          <>
            {events.length === 0 ? (
              <Empty>No events on this page.</Empty>
            ) : (
              <DataTable
                caption="Events in version order"
                rows={events}
                rowKey={(event) => event.event_id}
                columns={[
                  { header: 'Version', numeric: true, cell: (event) => event.stream_version },
                  { header: 'Event', cell: (event) => labels[event.event_type] ?? event.event_type },
                  { header: 'Owner', cell: (event) => event.payload.owner },
                  { header: 'Environment', cell: (event) => event.payload.environment ?? '–' },
                  { header: 'Recorded', cell: (event) => <Time ms={event.timestamp_unix_ms} /> },
                  { header: 'Command ID', cell: (event) => <Id value={event.command_id} /> },
                  { header: 'Correlation ID', cell: (event) => <Id value={event.correlation_id} /> },
                ]}
              />
            )}
            <Pager pages={pages} next={next_after_version} label="History" />
          </>
        )}
      </Loaded>
    </section>
  );
}
