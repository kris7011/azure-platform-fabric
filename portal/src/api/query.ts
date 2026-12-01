import { QueryClient } from '@tanstack/react-query';
import { ApiFailure } from './client';

/** Reads are retried once when the platform did not answer. A refusal is an answer. */
export function createQueryClient(): QueryClient {
  return new QueryClient({
    defaultOptions: {
      queries: {
        staleTime: 5_000,
        refetchOnWindowFocus: false,
        // The platform runs on this host, so the browser's network state says nothing about it.
        networkMode: 'always',
        retryDelay: 500,
        retry: (count, error) =>
          count < 1 && error instanceof ApiFailure && (error.kind === 'network' || error.kind === 'timeout'),
      },
      // A write is repeated only by the user, with the same command ID.
      mutations: { retry: false, networkMode: 'always' },
    },
  });
}
