import { useQuery } from '@tanstack/react-query';
import { useApi } from '../../api/context';
import type { ExecutionState } from '../../api/contracts';

const settled: ReadonlySet<ExecutionState> = new Set(['no_execution', 'succeeded', 'dead_lettered']);

/** Follows an execution until it settles and then only occasionally. */
export function useExecution(name: string) {
  const api = useApi();
  return useQuery({
    queryKey: ['execution', name],
    queryFn: ({ signal }) => api.execution(name, signal),
    refetchInterval: ({ state }) => (state.data && settled.has(state.data.state) ? 15_000 : 1_500),
  });
}
