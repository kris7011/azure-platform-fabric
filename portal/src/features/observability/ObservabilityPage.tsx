import { useState } from 'react';
import { useSession } from '../../api/context';
import { Empty } from '../../components/states';

const dashboards = [
  { uid: 'fabric-overview', title: 'Platform overview', about: 'Request rate, latency, readiness and the database.' },
  { uid: 'fabric-execution', title: 'Durable execution', about: 'Queue, attempts, retries and dead letters.' },
  { uid: 'fabric-slo', title: 'Objectives and recovery', about: 'Error budgets, burn rates and recovery drills.' },
  { uid: 'fabric-governance', title: 'Governance operations', about: 'Evaluations, approvals and exceptions.' },
];

const runbooks = [
  ['API incidents', 'api-incidents'],
  ['Database outage', 'database-outage'],
  ['Queue backlog', 'queue-backlog'],
  ['Worker recovery', 'worker-recovery'],
  ['Dead-letter recovery', 'dead-letter-recovery'],
  ['SLO burn rate', 'slo-burn-rate'],
  ['Collector outage', 'collector-outage'],
  ['Backup and restore', 'backup-and-restore'],
] as const;

export function ObservabilityPage() {
  const { links } = useSession();
  return (
    <section>
      <h1>Observability</h1>
      <p>Grafana shows metrics, objectives and traces and has its own sign-in. The portal only links to it.</p>
      <h2>Dashboards</h2>
      {links.grafana ? (
        <>
          <ul className="links">
            {dashboards.map((dashboard) => (
              <li key={dashboard.uid}>
                <a href={`${links.grafana ?? ''}/d/${dashboard.uid}`} target="_blank" rel="noopener noreferrer">{dashboard.title}</a>
                <span> {dashboard.about}</span>
              </li>
            ))}
          </ul>
          <TraceLookup grafana={links.grafana} />
        </>
      ) : (
        <Empty>No Grafana address is configured. Start the observability overlay and set PORTAL_GRAFANA_URL.</Empty>
      )}
      <h2>Runbooks</h2>
      <ul className="links">
        {runbooks.map(([label, file]) => (
          <li key={file}>
            <a href={`https://github.com/kris7011/azure-platform-fabric/blob/main/docs/runbooks/${file}.md`} rel="noreferrer">{label}</a>
          </li>
        ))}
      </ul>
      <h2>Reading the objectives</h2>
      <p>
        Targets are illustrative. With few events there is no ratio, and missing data means unknown instead of healthy.
        Recovery times are observations of single local drills.
      </p>
    </section>
  );
}

/** Every request of this portal starts a W3C trace. Its ID is in the API log next to the correlation ID. */
function TraceLookup({ grafana }: { grafana: string }) {
  const [trace, setTrace] = useState('');
  const valid = /^[0-9a-f]{32}$/.test(trace);
  const panes = JSON.stringify({
    trace: { datasource: 'fabric-tempo', queries: [{ refId: 'A', queryType: 'traceql', query: trace }] },
  });
  return (
    <form className="filter" onSubmit={(event) => event.preventDefault()}>
      <label>
        Trace ID
        <input value={trace} onChange={(event) => setTrace(event.target.value.trim())} spellCheck={false} autoComplete="off" />
      </label>
      {valid ? (
        <a href={`${grafana}/explore?schemaVersion=1&panes=${encodeURIComponent(panes)}`} target="_blank" rel="noopener noreferrer">
          Open trace
        </a>
      ) : (
        <span className="hint">Enter the 32 hexadecimal digits from the API log.</span>
      )}
    </form>
  );
}
