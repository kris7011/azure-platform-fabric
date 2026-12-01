import { useQuery } from '@tanstack/react-query';
import { useApi, useSession } from '../../api/context';
import { Badge, StageBadge } from '../../components/Badge';
import { DataTable, Facts, Id } from '../../components/data';
import { Empty, Loaded } from '../../components/states';
import { federation, policyBundle, workloadRoles } from './repository';

export function PlatformPage() {
  const { capabilities } = useSession();
  return (
    <section>
      <h1>Platform</h1>
      <p className="notice">
        Everything on this page is configuration or a reviewed template. Cloud execution is disabled, and no value was read
        from Azure.
      </p>
      <Facts
        items={[
          ['Offline Azure planning', enabled(capabilities.azure_planning)],
          ['Policy governance', enabled(capabilities.governance)],
          ['Assistance', capabilities.assistance.replaceAll('_', ' ')],
          ['Cloud execution', <Badge key="cloud">Disabled</Badge>],
        ]}
      />
      <LandingZones />
      <Policy />
      <Roles />
      <Federation />
    </section>
  );
}

function enabled(value: boolean) {
  return value ? <Badge tone="success">Configured</Badge> : <Badge>Not configured</Badge>;
}

function LandingZones() {
  const api = useApi();
  const session = useSession();
  const available = session.can('planner') && session.capabilities.azure_planning;
  const zones = useQuery({
    queryKey: ['landing-zones'],
    queryFn: ({ signal }) => api.landingZones(signal),
    enabled: available,
  });
  return (
    <section>
      <h2>Landing zones <StageBadge stage="planned" /> <StageBadge stage="not_deployed" /></h2>
      {available ? (
        <Loaded query={zones} label="Loading landing zones">
          {(data) => (
            <>
              <DataTable
                caption="Configured targets and networks"
                rows={data.zones}
                rowKey={(zone) => zone.name}
                columns={[
                  { header: 'Zone', cell: (zone) => zone.name },
                  { header: 'Workloads', cell: (zone) => zone.workload_environment ?? 'Shared hub' },
                  { header: 'Region', cell: (zone) => zone.region },
                  { header: 'Address space', cell: (zone) => <code>{zone.network.address}</code> },
                  { header: 'Workload subnet', cell: (zone) => <code>{zone.network.workloads}</code> },
                  { header: 'Private endpoints', cell: (zone) => <code>{zone.network.private_endpoints}</code> },
                  { header: 'Subscription', cell: (zone) => <Id value={zone.subscription_id} /> },
                ]}
              />
              <p className="hint">Compiled template <Id value={data.template_digest} /></p>
            </>
          )}
        </Loaded>
      ) : (
        <Empty>The operator&apos;s targets are visible to planners on an instance with offline planning.</Empty>
      )}
    </section>
  );
}

function Policy() {
  return (
    <section>
      <h2>Policy rules <StageBadge stage="validated" /></h2>
      <p>
        Repository bundle {policyBundle.name}, version {policyBundle.version}. An instance enforces the bundle that its
        operator activated, which can differ.
      </p>
      <DataTable
        caption="Rules of the repository bundle"
        rows={policyBundle.rules}
        rowKey={(rule) => rule.id}
        columns={[
          { header: 'Rule', cell: (rule) => rule.id },
          { header: 'Version', cell: (rule) => rule.version },
          { header: 'Effect', cell: (rule) => rule.effect },
          { header: 'Azure Policy definition', cell: (rule) => rule.azure_reference ?? 'Local only' },
        ]}
      />
    </section>
  );
}

function Roles() {
  return (
    <section>
      <h2>Azure RBAC requirements <StageBadge stage="validated" /> <StageBadge stage="not_deployed" /></h2>
      <p>Custom roles of the Bicep templates. They compile and lint offline, and no tenant has them.</p>
      {workloadRoles.map((role) => (
        <details key={role.name}>
          <summary>{role.name}</summary>
          <p>{role.description}</p>
          <ul>{role.actions.map((action) => <li key={action}><code>{action}</code></li>)}</ul>
        </details>
      ))}
    </section>
  );
}

function Federation() {
  return (
    <section>
      <h2>Workload identity federation <StageBadge stage="planned" /></h2>
      <p>Examples for review with placeholder identifiers. No federated credential exists.</p>
      <DataTable
        caption="Federated credential examples"
        rows={federation}
        rowKey={(credential) => credential.name}
        columns={[
          { header: 'Name', cell: (credential) => credential.name },
          { header: 'Issuer', cell: (credential) => <code>{credential.issuer}</code> },
          { header: 'Subject', cell: (credential) => <code>{credential.subject}</code> },
          { header: 'Audience', cell: (credential) => <code>{credential.audiences.join(', ')}</code> },
        ]}
      />
    </section>
  );
}
