import { useQuery } from '@tanstack/react-query';
import { useApi } from '../../api/context';
import { SourceBadge } from '../../components/Badge';
import { DataTable, Id, Time } from '../../components/data';
import { Pager, usePages } from '../../components/Pager';
import { Empty, Loaded } from '../../components/states';

/** `null` lists the evidence of every team, which the API allows to auditors only. */
export function EvidenceList({ workload }: { workload: string | null }) {
  const api = useApi();
  const pages = usePages<number>();
  const evidence = useQuery({
    queryKey: ['evidence', workload, pages.cursor],
    queryFn: ({ signal }) => api.evidence(workload, pages.cursor, signal),
  });
  return (
    <section>
      <h2>Evidence</h2>
      <p>Records are append-only and carry digests. The source says how each one came about.</p>
      <Loaded query={evidence} label="Loading evidence">
        {({ items, next_after }) => (
          <>
            {items.length === 0 ? (
              <Empty>No evidence has been recorded.</Empty>
            ) : (
              <DataTable
                caption="Evidence records"
                rows={items}
                rowKey={(row) => row.evidence.evidence_id}
                columns={[
                  { header: 'Sequence', numeric: true, cell: (row) => row.sequence },
                  { header: 'Kind', cell: (row) => row.evidence.kind.replaceAll('_', ' ') },
                  { header: 'Source', cell: (row) => <SourceBadge source={row.evidence.source_class} /> },
                  { header: 'Workload', cell: (row) => row.evidence.workload ?? '–' },
                  { header: 'Team', cell: (row) => row.evidence.team ?? '–' },
                  { header: 'Occurred', cell: (row) => <Time ms={row.evidence.occurred_at_ms} /> },
                  { header: 'Content digest', cell: (row) => <Id value={row.evidence.content_digest} /> },
                ]}
              />
            )}
            <Pager pages={pages} next={next_after} label="Evidence" />
          </>
        )}
      </Loaded>
    </section>
  );
}
