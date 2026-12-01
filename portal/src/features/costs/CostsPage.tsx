import { useState } from 'react';
import { useSession } from '../../api/context';
import type { CostScope } from '../../api/endpoints';
import { Empty } from '../../components/states';
import { CostTables } from './CostTables';
import { currentMonth } from './period';
import { PeriodField } from './PeriodField';

export function CostsPage() {
  const session = useSession();
  const [period, setPeriod] = useState(() => currentMonth());
  const teams = session.can('cost_reader') ? (session.teams ?? []) : [];
  const choices = [...(session.can('auditor') ? ['All teams'] : []), ...teams];
  const [choice, setChoice] = useState(choices[0]);
  const scope: CostScope = choice === 'All teams' ? { kind: 'audit' } : { kind: 'team', name: choice ?? '' };
  return (
    <section>
      <h1>Costs</h1>
      {choice === undefined ? (
        <Empty>Your identity has no team with cost access.</Empty>
      ) : (
        <>
          <div className="filter">
            <label>
              Scope
              <select value={choice} onChange={(event) => setChoice(event.target.value)}>
                {choices.map((value) => <option key={value}>{value}</option>)}
              </select>
            </label>
            <PeriodField value={period} onChange={setPeriod} />
          </div>
          <CostTables key={`${choice} ${period}`} scope={scope} period={period} />
        </>
      )}
    </section>
  );
}
