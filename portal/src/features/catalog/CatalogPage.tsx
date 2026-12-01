import { keepPreviousData, useQuery } from '@tanstack/react-query';
import { useState } from 'react';
import { Link } from 'react-router';
import { useApi, useSession } from '../../api/context';
import { environments } from '../../api/contracts';
import { StateBadge } from '../../components/Badge';
import { DataTable } from '../../components/data';
import { Pager, usePages } from '../../components/Pager';
import { Empty, Loaded } from '../../components/states';

export function CatalogPage() {
  const api = useApi();
  const session = useSession();
  const pages = usePages<string>();
  const [owner, setOwner] = useState('');
  const [environment, setEnvironment] = useState('');
  const filter = { owner, environment, after: pages.cursor };
  const catalog = useQuery({
    queryKey: ['catalog', filter],
    queryFn: ({ signal }) => api.catalog(filter, signal),
    placeholderData: keepPreviousData,
    refetchInterval: 10_000,
  });

  return (
    <section>
      <div className="heading">
        <h1>Workloads</h1>
        {session.can('contributor') ? (
          <div className="actions">
            <Link className="button" to="/register">Register name</Link>
            <Link className="button primary" to="/manifests/new">New manifest</Link>
          </div>
        ) : null}
      </div>
      <OwnerFilter
        onFilter={(value) => {
          pages.reset();
          setOwner(value);
        }}
        environment={environment}
        onEnvironment={(value) => {
          pages.reset();
          setEnvironment(value);
        }}
      />
      <Loaded query={catalog} label="Loading workloads">
        {({ items, next_after }) => (
          <>
            {items.length === 0 ? (
              <Empty>{owner || environment ? 'No workload matches this filter.' : 'No workload is registered yet.'}</Empty>
            ) : (
              <DataTable
                caption="Workload catalog"
                rows={items}
                rowKey={(row) => row.name}
                columns={[
                  { header: 'Name', cell: (row) => <Link to={`/workloads/${row.name}`}>{row.name}</Link> },
                  { header: 'Owner', cell: (row) => row.owner },
                  { header: 'Environment', cell: (row) => row.environment ?? 'No manifest' },
                  { header: 'Intent version', numeric: true, cell: (row) => row.stream_version },
                  { header: 'Desired version', numeric: true, cell: (row) => row.desired_version ?? '–' },
                  { header: 'Execution', cell: (row) => <StateBadge state={row.execution_state} /> },
                ]}
              />
            )}
            {/* While a page loads, the rows and the cursor of the page before it are still shown. */}
            <Pager pages={pages} next={catalog.isPlaceholderData ? null : next_after} label="Workload" />
          </>
        )}
      </Loaded>
    </section>
  );
}

interface FilterProps {
  onFilter: (owner: string) => void;
  environment: string;
  onEnvironment: (environment: string) => void;
}

function OwnerFilter({ onFilter, environment, onEnvironment }: FilterProps) {
  const [text, setText] = useState('');
  return (
    <form
      role="search"
      aria-label="Filter workloads"
      className="filter"
      onSubmit={(event) => {
        event.preventDefault();
        onFilter(text.trim());
      }}
    >
      <label>
        Owner
        <input value={text} onChange={(event) => setText(event.target.value)} autoComplete="off" spellCheck={false} />
      </label>
      <label>
        Environment
        <select value={environment} onChange={(event) => onEnvironment(event.target.value)}>
          <option value="">All</option>
          {environments.map((value) => <option key={value}>{value}</option>)}
        </select>
      </label>
      <button type="submit">Apply</button>
    </form>
  );
}
