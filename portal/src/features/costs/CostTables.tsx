import { useQuery } from '@tanstack/react-query';
import { useApi } from '../../api/context';
import type { CostScope } from '../../api/endpoints';
import { Badge, SourceBadge } from '../../components/Badge';
import { DataTable, Time } from '../../components/data';
import { Pager, usePages } from '../../components/Pager';
import { Empty, Loaded } from '../../components/states';

export function CostTables({ scope, period }: { scope: CostScope; period: string }) {
  return (
    <>
      <p className="notice warning">
        Synthetic data. These amounts come from imported fixtures. They are no estimate of a real bill and no Azure billing data.
      </p>
      <CostTable scope={scope} period={period} />
      <BudgetTable scope={scope} />
    </>
  );
}

function CostTable({ scope, period }: { scope: CostScope; period: string }) {
  const api = useApi();
  const pages = usePages<number>();
  const costs = useQuery({
    queryKey: ['costs', scope, period, pages.cursor],
    queryFn: ({ signal }) => api.costs(scope, period, pages.cursor, signal),
  });
  return (
    <section>
      <h2>Allocated costs, {period}</h2>
      <Loaded query={costs} label="Loading costs">
        {({ items, next_after }) => (
          <>
            {items.length === 0 ? (
              <Empty>No allocated cost is recorded for this scope and month. Without an allocation run, costs are unknown and not zero.</Empty>
            ) : (
              <DataTable
                caption="Allocated costs"
                rows={items.map((item, index) => ({ ...item, key: String(index) }))}
                rowKey={(row) => row.key}
                columns={[
                  { header: 'Workload', cell: (row) => row.workload ?? '–' },
                  { header: 'Team', cell: (row) => row.team ?? '–' },
                  { header: 'Environment', cell: (row) => row.environment ?? '–' },
                  { header: 'Kind', cell: (row) => row.kind.replaceAll('_', ' ') },
                  { header: 'Amount', numeric: true, cell: (row) => `${row.amount} ${row.currency}` },
                  { header: 'Basis', cell: (row) => row.basis },
                  { header: 'Source', cell: (row) => <SourceBadge source={row.source_class} /> },
                ]}
              />
            )}
            <Pager pages={pages} next={next_after} label="Cost" />
          </>
        )}
      </Loaded>
    </section>
  );
}

function BudgetTable({ scope }: { scope: CostScope }) {
  const api = useApi();
  const pages = usePages<number>();
  const budgets = useQuery({
    queryKey: ['budgets', scope, pages.cursor],
    queryFn: ({ signal }) => api.budgets(scope, pages.cursor, signal),
  });
  return (
    <section>
      <h2>Budget evaluations</h2>
      <p>A reached threshold is reported and stops nothing.</p>
      <Loaded query={budgets} label="Loading budgets">
        {({ items, next_after }) => (
          <>
            {items.length === 0 ? (
              <Empty>No budget has been evaluated.</Empty>
            ) : (
              <DataTable
                caption="Budget evaluations"
                rows={items}
                rowKey={(row) => String(row.sequence)}
                columns={[
                  { header: 'Budget', cell: ({ evaluation }) => evaluation.budget_id },
                  { header: 'Period', cell: ({ evaluation }) => `${evaluation.from} to ${evaluation.to}` },
                  { header: 'Amount', numeric: true, cell: ({ evaluation }) => `${evaluation.amount} ${evaluation.currency}` },
                  { header: 'Allocated', numeric: true, cell: ({ evaluation }) => `${evaluation.allocated_cost} ${evaluation.currency}` },
                  { header: 'State', cell: ({ evaluation }) => <Badge>{evaluation.state.replaceAll('_', ' ')}</Badge> },
                  { header: 'Months without data', cell: ({ evaluation }) => evaluation.missing_periods.join(', ') || 'None' },
                  { header: 'Evaluated', cell: ({ evaluation }) => <Time ms={evaluation.evaluated_at_ms} /> },
                ]}
              />
            )}
            <Pager pages={pages} next={next_after} label="Budget" />
          </>
        )}
      </Loaded>
    </section>
  );
}
