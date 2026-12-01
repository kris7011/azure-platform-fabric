import { useState } from 'react';
import { CostTables } from './CostTables';
import { currentMonth } from './period';
import { PeriodField } from './PeriodField';

export function WorkloadCosts({ name }: { name: string }) {
  const [period, setPeriod] = useState(() => currentMonth());
  return (
    <section>
      <PeriodField value={period} onChange={setPeriod} />
      <CostTables key={period} scope={{ kind: 'workload', name }} period={period} />
    </section>
  );
}
