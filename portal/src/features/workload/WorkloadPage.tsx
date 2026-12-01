import { useQuery } from '@tanstack/react-query';
import { NavLink, useParams } from 'react-router';
import { useApi, useSession, type Access } from '../../api/context';
import { Loaded } from '../../components/states';
import { WorkloadCosts } from '../costs/WorkloadCosts';
import { GovernanceSection } from '../governance/GovernanceSection';
import { EvidenceList } from '../audit/EvidenceList';
import { ManifestSection } from '../manifest/ManifestSection';
import { PlansSection } from '../planning/PlansSection';
import { ExecutionSection } from './ExecutionSection';
import { HistorySection } from './HistorySection';
import { OverviewSection } from './OverviewSection';

interface Section {
  path: string;
  label: string;
  visible: (session: Access) => boolean;
  render: (name: string) => React.ReactNode;
}

const sections: Section[] = [
  { path: '', label: 'Overview', visible: () => true, render: (name) => <OverviewSection name={name} /> },
  { path: 'manifest', label: 'Manifest', visible: () => true, render: (name) => <ManifestSection name={name} /> },
  { path: 'history', label: 'History', visible: () => true, render: (name) => <HistorySection name={name} /> },
  { path: 'execution', label: 'Execution', visible: () => true, render: (name) => <ExecutionSection name={name} /> },
  { path: 'plans', label: 'Plans', visible: (s) => s.authenticated, render: (name) => <PlansSection name={name} /> },
  {
    path: 'governance', label: 'Governance', visible: (s) => s.can('governance_reader'),
    render: (name) => <GovernanceSection name={name} />,
  },
  {
    path: 'evidence', label: 'Evidence', visible: (s) => s.can('governance_reader'),
    render: (name) => <EvidenceList workload={name} />,
  },
  { path: 'costs', label: 'Costs', visible: (s) => s.can('cost_reader'), render: (name) => <WorkloadCosts name={name} /> },
];

export function WorkloadPage() {
  const { name = '', section = '' } = useParams();
  const api = useApi();
  const session = useSession();
  const workload = useQuery({ queryKey: ['workload', name], queryFn: ({ signal }) => api.workload(name, signal) });
  const visible = sections.filter((entry) => entry.visible(session));
  const current = visible.find((entry) => entry.path === section);

  return (
    <section>
      <h1>{name}</h1>
      <Loaded query={workload} label="Loading workload">
        {({ owner }) => (
          <>
            <p className="lead">Owned by <strong>{owner}</strong></p>
            <nav aria-label="Workload" className="tabs">
              <ul>
                {visible.map((entry) => (
                  <li key={entry.path}>
                    <NavLink end to={`/workloads/${name}${entry.path ? `/${entry.path}` : ''}`}>{entry.label}</NavLink>
                  </li>
                ))}
              </ul>
            </nav>
            {current ? current.render(name) : <p>This section does not exist or is not available to you.</p>}
          </>
        )}
      </Loaded>
    </section>
  );
}
