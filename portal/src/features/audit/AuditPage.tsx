import { useQuery } from '@tanstack/react-query';
import { useApi } from '../../api/context';
import { Badge, type Tone } from '../../components/Badge';
import { DataTable } from '../../components/data';
import { Loaded } from '../../components/states';
import { EvidenceList } from './EvidenceList';

const availability: Record<string, [Tone, string]> = {
  available: ['info', 'Records exist'],
  partial: ['warning', 'Some records exist'],
  missing: ['danger', 'No records'],
  not_collected: ['neutral', 'Not collected'],
};

export function AuditPage() {
  const api = useApi();
  const controls = useQuery({ queryKey: ['controls'], queryFn: ({ signal }) => api.controls(signal) });
  return (
    <section>
      <h1>Audit</h1>
      <h2>Candidate control mapping</h2>
      <Loaded query={controls} label="Loading controls">
        {(report) => (
          <>
            <p className="notice warning">{report.statement}</p>
            <p>{report.framework}, mapping version {report.mapping_version}, evidence through sequence {report.through_sequence}.</p>
            <DataTable
              caption="Controls and collected evidence"
              rows={report.controls}
              rowKey={(control) => control.reference}
              columns={[
                { header: 'Control', cell: (control) => control.reference },
                { header: 'Objective', cell: (control) => control.objective },
                { header: 'Implementation', cell: (control) => control.implementation_status },
                {
                  header: 'Evidence',
                  cell: (control) => {
                    const [tone, label] = availability[control.evidence_availability] ?? ['neutral', control.evidence_availability];
                    return <Badge tone={tone}>{label}</Badge>;
                  },
                },
                {
                  header: 'Records', numeric: true,
                  cell: (control) => control.observed_evidence.reduce((sum, entry) => sum + entry.records, 0),
                },
                {
                  header: 'Known gaps',
                  cell: (control) => <ul>{control.known_gaps.map((gap) => <li key={gap}>{gap}</li>)}</ul>,
                },
              ]}
            />
          </>
        )}
      </Loaded>
      <EvidenceList workload={null} />
    </section>
  );
}
